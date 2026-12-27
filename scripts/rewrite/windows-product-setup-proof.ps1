# Ordinary-user hosted proof of fresh v5 Setup and same-account Core/Home startup.
# Runs only after the opt-in same-job product MSI prototype on a stock windows-2025
# runner. It creates one disposable standard local user, installs the same-job MSI
# per-user as that user, launches the single ComGu5Desktop.exe app (which hosts the
# Core runtime in-process), drives the native first-root Setup consent, verifies the
# fresh record and the hosted Home window, closes the hosted Home window for a clean
# authenticated shutdown, then restarts the app and verifies the existing defaults
# reopen with only the hosted Home window and no Setup. No artifact is retained or
# published.
[CmdletBinding(PositionalBinding = $false)]
param([switch]$UpgradeFrom501)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false

$script:Facts = [ordered]@{}
$script:Phase = 'qualification'
$script:Outcome = $null
$script:Reason = $null
$script:ExitCode = 0
$script:UserName = if ($UpgradeFrom501) { 'comgu5upgrade' } else { 'comgu5proof' }
$script:PriorState = $null
$script:ProofCli = $null
$script:Password = $null
$script:UserCreated = $false
$script:OriginalErrorMode = $null
$script:OriginalInstallerKey = $null
$script:OriginalDisableMsi = $null
$script:CoreProcess = [IntPtr]::Zero
$script:CorePid = 0
$script:CoreWindow = [IntPtr]::Zero
$script:DesktopPid = 0
$script:DesktopWindow = [IntPtr]::Zero
$script:StagingDirectory = if ($UpgradeFrom501) { 'C:\Users\Public\ComGu5UpgradeProof' } else { 'C:\Users\Public\ComGu5Proof' }
$script:ProbeOutDirectory = Join-Path $script:StagingDirectory 'out'
$script:ProfileDirectory = Join-Path 'C:\Users' $script:UserName
$script:InstallDirectory = Join-Path $script:ProfileDirectory 'AppData\Local\ComGu5NativeProgram'
$script:StateDirectory = Join-Path $script:ProfileDirectory 'AppData\Local\ComGu5NativeState'

$nativeSource = @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class ComGu5ProofNative
{
    public const int SW_SHOWNORMAL = 1;
    public const uint WM_CLOSE = 0x0010;
    public const uint WM_COMMAND = 0x0111;
    public const uint BM_CLICK = 0x00F5;
    public const uint WM_GETTEXT = 0x000D;
    public const int IDYES = 6;
    public const uint SMTO_ABORTIFHUNG = 0x0002;
    public const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000;
    public const uint PROCESS_TERMINATE = 0x0001;
    public const uint SYNCHRONIZE = 0x00100000;
    public const uint TOKEN_QUERY = 0x0008;
    public const int TokenUser = 1;
    public const int TokenElevation = 20;
    public const uint LOGON_WITH_PROFILE = 0x00000001;
    public const uint CREATE_UNICODE_ENVIRONMENT = 0x00000400;
    public const uint CREATE_NO_WINDOW = 0x08000000;
    public const uint WAIT_OBJECT_0 = 0x00000000;
    public const uint WAIT_TIMEOUT = 0x00000102;
    public const int SM_REMOTESESSION = 0x1000;
    public const int SM_REMOTECONTROL = 0x2001;
    public const int SE_WINDOW_OBJECT = 7;
    public const uint DACL_SECURITY_INFORMATION = 0x00000004;
    public const uint READ_CONTROL = 0x00020000;
    public const uint WRITE_DAC = 0x00040000;
    public const uint WINSTA_ALL_ACCESS = 0x0000037F;
    public const uint DESKTOP_ALL_ACCESS = 0x000001FF;
    public const int GRANT_ACCESS = 1;
    public const uint NO_INHERITANCE = 0;
    public const int TRUSTEE_IS_SID = 0;
    public const int TRUSTEE_IS_USER = 1;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFOW
    {
        public int cb;
        public string lpReserved;
        public string lpDesktop;
        public string lpTitle;
        public int dwX;
        public int dwY;
        public int dwXSize;
        public int dwYSize;
        public int dwXCountChars;
        public int dwYCountChars;
        public int dwFillAttribute;
        public int dwFlags;
        public short wShowWindow;
        public short cbReserved2;
        public IntPtr lpReserved2;
        public IntPtr hStdInput;
        public IntPtr hStdOutput;
        public IntPtr hStdError;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct PROCESS_INFORMATION
    {
        public IntPtr hProcess;
        public IntPtr hThread;
        public int dwProcessId;
        public int dwThreadId;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct TRUSTEE_W
    {
        public IntPtr pMultipleTrustee;
        public int MultipleTrusteeOperation;
        public int TrusteeForm;
        public int TrusteeType;
        public IntPtr ptstrName;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct EXPLICIT_ACCESS_W
    {
        public uint grfAccessPermissions;
        public int grfAccessMode;
        public uint grfInheritance;
        public TRUSTEE_W Trustee;
    }

    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool CreateProcessWithLogonW(string lpUsername, string lpDomain, string lpPassword,
        uint dwLogonFlags, string lpApplicationName, StringBuilder lpCommandLine, uint dwCreationFlags,
        IntPtr lpEnvironment, string lpCurrentDirectory, ref STARTUPINFOW lpStartupInfo,
        out PROCESS_INFORMATION lpProcessInformation);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool LogonUserW(string lpszUsername, string lpszDomain, string lpszPassword,
        int dwLogonType, int dwLogonProvider, out IntPtr phToken);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern bool DuplicateTokenEx(IntPtr hExistingToken, uint dwDesiredAccess, IntPtr lpTokenAttributes,
        int ImpersonationLevel, int TokenType, out IntPtr phNewToken);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool CreateProcessWithTokenW(IntPtr hToken, uint dwLogonFlags, string lpApplicationName,
        StringBuilder lpCommandLine, uint dwCreationFlags, IntPtr lpEnvironment, string lpCurrentDirectory,
        ref STARTUPINFOW lpStartupInfo, out PROCESS_INFORMATION lpProcessInformation);

    [DllImport("userenv.dll", SetLastError = true)]
    public static extern bool CreateEnvironmentBlock(out IntPtr lpEnvironment, IntPtr hToken, bool bInherit);

    [DllImport("userenv.dll", SetLastError = true)]
    public static extern bool DestroyEnvironmentBlock(IntPtr lpEnvironment);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern uint WaitForSingleObject(IntPtr hHandle, uint dwMilliseconds);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GetExitCodeProcess(IntPtr hProcess, out uint lpExitCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool TerminateProcess(IntPtr hProcess, uint uExitCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool CloseHandle(IntPtr hObject);

    [DllImport("kernel32.dll")]
    public static extern uint GetCurrentThreadId();

    [DllImport("kernel32.dll")]
    public static extern uint GetCurrentProcessId();

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, int dwProcessId);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool QueryFullProcessImageNameW(IntPtr hProcess, uint dwFlags, StringBuilder lpExeName, ref uint lpdwSize);

    [DllImport("userenv.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool GetUserProfileDirectoryW(IntPtr hToken, StringBuilder lpProfileDir, ref uint lpcchSize);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr OpenMutexW(uint dwDesiredAccess, bool bInheritHandle, string lpName);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool ReleaseMutex(IntPtr hMutex);

    [DllImport("user32.dll", SetLastError = true)]
    public static extern IntPtr GetThreadDesktop(uint dwThreadId);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool GetUserObjectInformationW(IntPtr hObj, int nIndex, StringBuilder pvInfo, int nLength, out int lpnLengthNeeded);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool LookupPrivilegeValueW(string lpSystemName, string lpName, out long lpLuid);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern bool AdjustTokenPrivileges(IntPtr TokenHandle, bool DisableAllPrivileges, IntPtr NewState, int BufferLength, IntPtr PreviousState, out int ReturnLength);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern IntPtr OpenThreadWaitChainSession(uint Flags, IntPtr callback);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern bool GetThreadWaitChain(IntPtr WctHandle, IntPtr Context, uint Flags, uint ThreadId, ref uint NodeCount, IntPtr NodeInfoArray, out int IsCycle);

    [DllImport("advapi32.dll")]
    public static extern void CloseThreadWaitChainSession(IntPtr WctHandle);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern bool OpenProcessToken(IntPtr ProcessHandle, uint DesiredAccess, out IntPtr TokenHandle);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern bool GetTokenInformation(IntPtr TokenHandle, int TokenInformationClass, IntPtr TokenInformation, int TokenInformationLength, out int ReturnLength);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool ConvertSidToStringSidW(IntPtr Sid, out IntPtr StringSid);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool ConvertStringSidToSidW(string StringSid, out IntPtr Sid);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern IntPtr LocalFree(IntPtr hMem);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool ProcessIdToSessionId(uint dwProcessId, out uint pSessionId);

    [DllImport("kernel32.dll")]
    public static extern uint WTSGetActiveConsoleSessionId();

    [DllImport("user32.dll")]
    public static extern int GetSystemMetrics(int nIndex);

    [DllImport("user32.dll", SetLastError = true)]
    public static extern IntPtr OpenInputDesktop(uint dwFlags, bool fInherit, uint dwDesiredAccess);

    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool CloseDesktop(IntPtr hDesktop);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr OpenWindowStationW(string lpszWinSta, bool fInherit, uint dwDesiredAccess);

    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool CloseWindowStation(IntPtr hWinSta);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr OpenDesktopW(string lpszDesktop, uint dwFlags, bool fInherit, uint dwDesiredAccess);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern uint GetSecurityInfo(IntPtr handle, int ObjectType, uint SecurityInfo, out IntPtr ppsidOwner, out IntPtr ppsidGroup, out IntPtr ppDacl, out IntPtr ppSacl, out IntPtr ppSecurityDescriptor);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern uint SetSecurityInfo(IntPtr handle, int ObjectType, uint SecurityInfo, IntPtr psidOwner, IntPtr psidGroup, IntPtr pDacl, IntPtr pSacl);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern uint SetEntriesInAclW(uint cCountOfExplicitEntries, ref EXPLICIT_ACCESS_W pListOfExplicitEntries, IntPtr OldAcl, out IntPtr NewAcl);

    [DllImport("user32.dll")]
    public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern bool EnumChildWindows(IntPtr hWndParent, EnumWindowsProc lpEnumFunc, IntPtr lParam);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder lpString, int nMaxCount);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetClassNameW(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);

    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool IsWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll")]
    public static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool BringWindowToTop(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

    [DllImport("user32.dll")]
    public static extern IntPtr GetDlgItem(IntPtr hDlg, int nIDDlgItem);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern bool PostMessageW(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);

    [DllImport("user32.dll")]
    public static extern IntPtr SetFocus(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);

    [DllImport("user32.dll")]
    public static extern bool SwitchToThisWindow(IntPtr hWnd, bool fAltTab);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr SendMessageTimeoutW(IntPtr hWnd, uint Msg, IntPtr wParam, StringBuilder lParam, uint fuFlags, uint uTimeout, out IntPtr lpdwResult);

    public static int GetCurrentSession()
    {
        uint session;
        if (!ProcessIdToSessionId(GetCurrentProcessId(), out session)) return -1;
        return (int)session;
    }

    public static int GetConsoleSessionId()
    {
        return unchecked((int)WTSGetActiveConsoleSessionId());
    }

    public static bool InputDesktopAvailable()
    {
        IntPtr desktop = OpenInputDesktop(0, false, 0x0001);
        if (desktop == IntPtr.Zero) return false;
        CloseDesktop(desktop);
        return true;
    }

    public static bool CurrentTokenElevated()
    {
        IntPtr process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, (int)GetCurrentProcessId());
        if (process == IntPtr.Zero) return true;
        try
        {
            IntPtr token;
            if (!OpenProcessToken(process, TOKEN_QUERY, out token)) return true;
            try
            {
                IntPtr buffer = Marshal.AllocHGlobal(4);
                try
                {
                    int needed;
                    if (!GetTokenInformation(token, TokenElevation, buffer, 4, out needed)) return true;
                    return Marshal.ReadInt32(buffer) != 0;
                }
                finally { Marshal.FreeHGlobal(buffer); }
            }
            finally { CloseHandle(token); }
        }
        finally { CloseHandle(process); }
    }

    public static string GetProcessSid(int pid)
    {
        IntPtr process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if (process == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "OpenProcess");
        try
        {
            IntPtr token;
            if (!OpenProcessToken(process, TOKEN_QUERY, out token)) throw new Win32Exception(Marshal.GetLastWin32Error(), "OpenProcessToken");
            try
            {
                int needed = 0;
                GetTokenInformation(token, TokenUser, IntPtr.Zero, 0, out needed);
                if (needed <= 0) throw new Win32Exception(Marshal.GetLastWin32Error(), "GetTokenInformationSize");
                IntPtr buffer = Marshal.AllocHGlobal(needed);
                try
                {
                    if (!GetTokenInformation(token, TokenUser, buffer, needed, out needed)) throw new Win32Exception(Marshal.GetLastWin32Error(), "GetTokenInformation");
                    IntPtr sid = Marshal.ReadIntPtr(buffer);
                    IntPtr stringSid;
                    if (!ConvertSidToStringSidW(sid, out stringSid)) throw new Win32Exception(Marshal.GetLastWin32Error(), "ConvertSidToStringSid");
                    try { return Marshal.PtrToStringUni(stringSid); }
                    finally { LocalFree(stringSid); }
                }
                finally { Marshal.FreeHGlobal(buffer); }
            }
            finally { CloseHandle(token); }
        }
        finally { CloseHandle(process); }
    }

    public static bool IsProcessElevated(int pid)
    {
        IntPtr process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if (process == IntPtr.Zero) return true;
        try
        {
            IntPtr token;
            if (!OpenProcessToken(process, TOKEN_QUERY, out token)) return true;
            try
            {
                IntPtr buffer = Marshal.AllocHGlobal(4);
                try
                {
                    int needed;
                    if (!GetTokenInformation(token, TokenElevation, buffer, 4, out needed)) return true;
                    return Marshal.ReadInt32(buffer) != 0;
                }
                finally { Marshal.FreeHGlobal(buffer); }
            }
            finally { CloseHandle(token); }
        }
        finally { CloseHandle(process); }
    }

    public static int GetProcessSession(int pid)
    {
        uint session;
        if (!ProcessIdToSessionId((uint)pid, out session)) return -1;
        return (int)session;
    }

    public static string GetProcessImage(int pid)
    {
        IntPtr process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if (process == IntPtr.Zero) return "";
        try
        {
            StringBuilder builder = new StringBuilder(1024);
            uint size = (uint)builder.Capacity;
            if (!QueryFullProcessImageNameW(process, 0, builder, ref size)) return "";
            return builder.ToString();
        }
        finally { CloseHandle(process); }
    }

    public static string GetCurrentDesktopName()
    {
        IntPtr desktop = GetThreadDesktop(GetCurrentThreadId());
        if (desktop == IntPtr.Zero) return "";
        StringBuilder builder = new StringBuilder(256);
        int needed;
        if (!GetUserObjectInformationW(desktop, 2, builder, builder.Capacity * 2, out needed)) return "";
        return builder.ToString();
    }

    public static string GetProcessDesktopName(int pid)
    {
        try
        {
            using (System.Diagnostics.Process process = System.Diagnostics.Process.GetProcessById(pid))
            {
                foreach (System.Diagnostics.ProcessThread thread in process.Threads)
                {
                    IntPtr desktop = GetThreadDesktop((uint)thread.Id);
                    if (desktop == IntPtr.Zero) return "thread_error" + Marshal.GetLastWin32Error();
                    StringBuilder builder = new StringBuilder(256);
                    int needed;
                    if (GetUserObjectInformationW(desktop, 2, builder, builder.Capacity * 2, out needed))
                        return builder.ToString();
                    return "desk_error" + Marshal.GetLastWin32Error();
                }
            }
        }
        catch { }
        return "";
    }

    public static bool EnableDebugPrivilege()
    {
        IntPtr process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, (int)GetCurrentProcessId());
        if (process == IntPtr.Zero) return false;
        try
        {
            IntPtr token;
            if (!OpenProcessToken(process, 0x0020 | 0x0008, out token)) return false;
            try
            {
                long luid;
                if (!LookupPrivilegeValueW(null, "SeDebugPrivilege", out luid)) return false;
                IntPtr buffer = Marshal.AllocHGlobal(16);
                try
                {
                    Marshal.WriteInt32(buffer, 0, 1);
                    Marshal.WriteInt64(buffer, 4, luid);
                    Marshal.WriteInt32(buffer, 12, 2);
                    int needed;
                    bool ok = AdjustTokenPrivileges(token, false, buffer, 0, IntPtr.Zero, out needed);
                    return ok && Marshal.GetLastWin32Error() == 0;
                }
                finally { Marshal.FreeHGlobal(buffer); }
            }
            finally { CloseHandle(token); }
        }
        finally { CloseHandle(process); }
    }

    public static string WaitChainAll(int pid)
    {
        System.Collections.Generic.List<string> results = new System.Collections.Generic.List<string>();
        try
        {
            using (System.Diagnostics.Process process = System.Diagnostics.Process.GetProcessById(pid))
            {
                IntPtr session = OpenThreadWaitChainSession(0, IntPtr.Zero);
                if (session == IntPtr.Zero) return "session_error" + Marshal.GetLastWin32Error();
                try
                {
                    int size = 280;
                    IntPtr nodes = Marshal.AllocHGlobal(16 * size);
                    try
                    {
                        foreach (System.Diagnostics.ProcessThread thread in process.Threads)
                        {
                            uint count = 16;
                            int cycle;
                            bool ok = GetThreadWaitChain(session, IntPtr.Zero, 1, (uint)thread.Id, ref count, nodes, out cycle);
                            int error = ok ? 0 : Marshal.GetLastWin32Error();
                            if (!ok && error != 234) { results.Add(thread.Id + ":err" + error); continue; }
                            if (count > 16) count = 16;
                            System.Collections.Generic.List<string> parts = new System.Collections.Generic.List<string>();
                            for (int i = 0; i < count; i++)
                            {
                                IntPtr node = IntPtr.Add(nodes, i * size);
                                int type = Marshal.ReadInt32(node, 0);
                                int status = Marshal.ReadInt32(node, 4);
                                if (type == 8)
                                {
                                    int p = Marshal.ReadInt32(node, 8);
                                    int t = Marshal.ReadInt32(node, 12);
                                    parts.Add("t" + p + ":" + t + ":" + status);
                                }
                                else if (type == 4)
                                {
                                    string name = Marshal.PtrToStringUni(IntPtr.Add(node, 8), 64);
                                    int zero = name.IndexOf('\0');
                                    if (zero >= 0) name = name.Substring(0, zero);
                                    parts.Add("a:" + status + ":" + name);
                                }
                                else
                                {
                                    parts.Add("y" + type + ":" + status);
                                }
                            }
                            results.Add(thread.Id + "=" + string.Join(",", parts.ToArray()));
                            if (results.Count >= 24) break;
                        }
                    }
                    finally { Marshal.FreeHGlobal(nodes); }
                }
                finally { CloseThreadWaitChainSession(session); }
            }
        }
        catch { }
        return string.Join(";", results.ToArray());
    }

    public static string WaitChainSummary(int pid)
    {
        uint threadId = 0;
        try
        {
            using (System.Diagnostics.Process process = System.Diagnostics.Process.GetProcessById(pid))
            {
                foreach (System.Diagnostics.ProcessThread thread in process.Threads)
                {
                    threadId = (uint)thread.Id;
                    break;
                }
            }
        }
        catch { return "no_thread"; }
        if (threadId == 0) return "no_thread";
        IntPtr session = OpenThreadWaitChainSession(0, IntPtr.Zero);
        if (session == IntPtr.Zero) return "session_error" + Marshal.GetLastWin32Error();
        try
        {
            uint count = 16;
            int size = 280;
            IntPtr nodes = Marshal.AllocHGlobal((int)(count * (uint)size));
            try
            {
                int cycle;
                bool ok = GetThreadWaitChain(session, IntPtr.Zero, 1, threadId, ref count, nodes, out cycle);
                int error = ok ? 0 : Marshal.GetLastWin32Error();
                if (!ok && error != 234 && count == 0) return "error" + error;
                if (count > 16) count = 16;
                System.Collections.Generic.List<string> parts = new System.Collections.Generic.List<string>();
                for (int i = 0; i < count; i++)
                {
                    IntPtr node = IntPtr.Add(nodes, i * size);
                    int type = Marshal.ReadInt32(node, 0);
                    int status = Marshal.ReadInt32(node, 4);
                    if (type == 8)
                    {
                        int p = Marshal.ReadInt32(node, 8);
                        int t = Marshal.ReadInt32(node, 12);
                        string image = "";
                        try { image = System.IO.Path.GetFileName(GetProcessImage(p)); } catch { }
                        parts.Add("thread:" + p + ":" + t + ":" + status + ":" + image);
                    }
                    else if (type == 4)
                    {
                        string name = Marshal.PtrToStringUni(IntPtr.Add(node, 8), 64);
                        int zero = name.IndexOf('\0');
                        if (zero >= 0) name = name.Substring(0, zero);
                        parts.Add("alpc:" + status + ":" + name);
                    }
                    else
                    {
                        string name = Marshal.PtrToStringUni(IntPtr.Add(node, 8), 64);
                        int zero = name.IndexOf('\0');
                        if (zero >= 0) name = name.Substring(0, zero);
                        parts.Add("type" + type + ":" + status + ":" + name);
                    }
                }
                return string.Join(";", parts.ToArray());
            }
            finally { Marshal.FreeHGlobal(nodes); }
        }
        finally { CloseThreadWaitChainSession(session); }
    }

    public static string MutexState(string name)
    {
        IntPtr handle = OpenMutexW(SYNCHRONIZE, false, name);
        if (handle == IntPtr.Zero)
        {
            int error = Marshal.GetLastWin32Error();
            return error == 2 ? "absent" : "error" + error;
        }
        try
        {
            uint wait = WaitForSingleObject(handle, 0);
            if (wait == WAIT_OBJECT_0)
            {
                ReleaseMutex(handle);
                return "free";
            }
            return wait == WAIT_TIMEOUT ? "held" : "unknown";
        }
        finally { CloseHandle(handle); }
    }

    public static string GetProcessProfileDirectory(int pid)
    {
        IntPtr process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if (process == IntPtr.Zero) return "";
        try { return GetHandleProfileDirectory(process); }
        finally { CloseHandle(process); }
    }

    public static string GetHandleProfileDirectory(IntPtr process)
    {
        IntPtr token;
        if (!OpenProcessToken(process, TOKEN_QUERY, out token)) return "";
        try
        {
            uint size = 0;
            GetUserProfileDirectoryW(token, null, ref size);
            if (size == 0 || size > 1024) return "";
            StringBuilder builder = new StringBuilder((int)size);
            if (!GetUserProfileDirectoryW(token, builder, ref size)) return "";
            return builder.ToString();
        }
        finally { CloseHandle(token); }
    }

    public static bool TokenHasWellKnownGroup(int pid, string sidString)
    {
        IntPtr process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if (process == IntPtr.Zero) return false;
        try
        {
            IntPtr token;
            if (!OpenProcessToken(process, TOKEN_QUERY, out token)) return false;
            try
            {
                int needed = 0;
                GetTokenInformation(token, 2, IntPtr.Zero, 0, out needed);
                if (needed <= 0 || needed > 65536) return false;
                IntPtr buffer = Marshal.AllocHGlobal(needed);
                try
                {
                    if (!GetTokenInformation(token, 2, buffer, needed, out needed)) return false;
                    int count = Marshal.ReadInt32(buffer);
                    IntPtr array = IntPtr.Add(buffer, 8);
                    int stride = IntPtr.Size * 2;
                    for (int i = 0; i < count; i++)
                    {
                        IntPtr sid = Marshal.ReadIntPtr(array, i * stride);
                        if (sid == IntPtr.Zero) continue;
                        IntPtr sidStringPtr;
                        if (!ConvertSidToStringSidW(sid, out sidStringPtr)) continue;
                        string value;
                        try { value = Marshal.PtrToStringUni(sidStringPtr); }
                        finally { LocalFree(sidStringPtr); }
                        if (string.Equals(value, sidString, StringComparison.OrdinalIgnoreCase)) return true;
                    }
                    return false;
                }
                finally { Marshal.FreeHGlobal(buffer); }
            }
            finally { CloseHandle(token); }
        }
        finally { CloseHandle(process); }
    }

    public static string DescribeProcessWindows(int pid)
    {
        System.Collections.Generic.List<string> rows = new System.Collections.Generic.List<string>();
        EnumWindows(delegate(IntPtr hwnd, IntPtr lparam)
        {
            uint windowPid;
            GetWindowThreadProcessId(hwnd, out windowPid);
            if ((int)windowPid != pid) return true;
            string cls = GetClassName(hwnd);
            string title = GetWindowTitle(hwnd);
            if (title.Length > 80) title = title.Substring(0, 80);
            rows.Add(cls + (IsWindowVisible(hwnd) ? "+" : "-") + ":" + title);
            return rows.Count < 6;
        }, IntPtr.Zero);
        return string.Join(";", rows.ToArray());
    }

    public static bool IsProcessAlive(int pid)
    {
        IntPtr process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, false, pid);
        if (process == IntPtr.Zero) return false;
        try
        {
            return WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
        }
        finally { CloseHandle(process); }
    }

    public static IntPtr OpenProcessForTerminate(int pid)
    {
        return OpenProcess(PROCESS_TERMINATE, false, pid);
    }

    public static PROCESS_INFORMATION StartProcess(string user, string password, string application, string commandLine, string desktop, bool noWindow, string currentDirectory)
    {
        return StartProcessEx(user, password, application, commandLine, desktop, noWindow, currentDirectory, LOGON_WITH_PROFILE);
    }

    public static PROCESS_INFORMATION StartProcessEx(string user, string password, string application, string commandLine, string desktop, bool noWindow, string currentDirectory, uint logonFlags)
    {
        STARTUPINFOW info = new STARTUPINFOW();
        info.cb = Marshal.SizeOf(typeof(STARTUPINFOW));
        info.lpDesktop = string.IsNullOrEmpty(desktop) ? null : desktop;
        PROCESS_INFORMATION process;
        StringBuilder command = new StringBuilder(commandLine);
        uint flags = CREATE_UNICODE_ENVIRONMENT | (noWindow ? CREATE_NO_WINDOW : 0);
        bool ok = CreateProcessWithLogonW(user, Environment.MachineName, password, logonFlags,
            application, command, flags, IntPtr.Zero, currentDirectory, ref info, out process);
        if (!ok) throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateProcessWithLogonW");
        CloseHandle(process.hThread);
        process.hThread = IntPtr.Zero;
        return process;
    }

    public static PROCESS_INFORMATION StartProcessWithToken(string user, string password, string application, string commandLine, string desktop, bool noWindow, string currentDirectory)
    {
        IntPtr token;
        if (!LogonUserW(user, Environment.MachineName, password, 2, 0, out token))
            throw new Win32Exception(Marshal.GetLastWin32Error(), "LogonUser");
        try
        {
            IntPtr primary;
            if (!DuplicateTokenEx(token, 0xF01FF, IntPtr.Zero, 2, 1, out primary))
                throw new Win32Exception(Marshal.GetLastWin32Error(), "DuplicateTokenEx");
            try
            {
                IntPtr env;
                bool envOk = CreateEnvironmentBlock(out env, primary, false);
                try
                {
                    STARTUPINFOW info = new STARTUPINFOW();
                    info.cb = Marshal.SizeOf(typeof(STARTUPINFOW));
                    info.lpDesktop = string.IsNullOrEmpty(desktop) ? null : desktop;
                    PROCESS_INFORMATION process;
                    StringBuilder command = new StringBuilder(commandLine);
                    uint flags = CREATE_UNICODE_ENVIRONMENT | (noWindow ? CREATE_NO_WINDOW : 0);
                    bool ok = CreateProcessWithTokenW(primary, LOGON_WITH_PROFILE, application, command, flags,
                        envOk ? env : IntPtr.Zero, currentDirectory, ref info, out process);
                    if (!ok) throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateProcessWithTokenW");
                    CloseHandle(process.hThread);
                    process.hThread = IntPtr.Zero;
                    return process;
                }
                finally { if (envOk) DestroyEnvironmentBlock(env); }
            }
            finally { CloseHandle(primary); }
        }
        finally { CloseHandle(token); }
    }

    public static int WaitProcess(IntPtr process, uint timeoutMs)
    {
        uint wait = WaitForSingleObject(process, timeoutMs);
        if (wait == WAIT_TIMEOUT) return -1;
        if (wait != WAIT_OBJECT_0) throw new Win32Exception(Marshal.GetLastWin32Error(), "WaitForSingleObject");
        uint code;
        if (!GetExitCodeProcess(process, out code)) throw new Win32Exception(Marshal.GetLastWin32Error(), "GetExitCodeProcess");
        return unchecked((int)code);
    }

    public static void GrantDesktopAccess(string sidString)
    {
        IntPtr sid;
        if (!ConvertStringSidToSidW(sidString, out sid)) throw new Win32Exception(Marshal.GetLastWin32Error(), "ConvertStringSidToSid");
        try
        {
            IntPtr station = OpenWindowStationW("WinSta0", false, READ_CONTROL | WRITE_DAC | WINSTA_ALL_ACCESS);
            if (station == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "OpenWindowStation");
            try { AddAce(station, sid, WINSTA_ALL_ACCESS); }
            finally { CloseWindowStation(station); }
            IntPtr desktop = OpenDesktopW("Default", 0, false, READ_CONTROL | WRITE_DAC | DESKTOP_ALL_ACCESS);
            if (desktop == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "OpenDesktop");
            try { AddAce(desktop, sid, DESKTOP_ALL_ACCESS); }
            finally { CloseDesktop(desktop); }
        }
        finally { LocalFree(sid); }
    }

    private static void AddAce(IntPtr handle, IntPtr sid, uint accessMask)
    {
        IntPtr owner;
        IntPtr group;
        IntPtr dacl;
        IntPtr sacl;
        IntPtr descriptor;
        uint result = GetSecurityInfo(handle, SE_WINDOW_OBJECT, DACL_SECURITY_INFORMATION, out owner, out group, out dacl, out sacl, out descriptor);
        if (result != 0) throw new Win32Exception((int)result, "GetSecurityInfo");
        try
        {
            EXPLICIT_ACCESS_W entry = new EXPLICIT_ACCESS_W();
            entry.grfAccessPermissions = accessMask;
            entry.grfAccessMode = GRANT_ACCESS;
            entry.grfInheritance = NO_INHERITANCE;
            entry.Trustee.pMultipleTrustee = IntPtr.Zero;
            entry.Trustee.MultipleTrusteeOperation = 0;
            entry.Trustee.TrusteeForm = TRUSTEE_IS_SID;
            entry.Trustee.TrusteeType = TRUSTEE_IS_USER;
            entry.Trustee.ptstrName = sid;
            IntPtr newAcl;
            uint error = SetEntriesInAclW(1, ref entry, dacl, out newAcl);
            if (error != 0) throw new Win32Exception((int)error, "SetEntriesInAcl");
            try
            {
                uint set = SetSecurityInfo(handle, SE_WINDOW_OBJECT, DACL_SECURITY_INFORMATION, IntPtr.Zero, IntPtr.Zero, newAcl, IntPtr.Zero);
                if (set != 0) throw new Win32Exception((int)set, "SetSecurityInfo");
            }
            finally { LocalFree(newAcl); }
        }
        finally { LocalFree(descriptor); }
    }

    public static string GetWindowTitle(IntPtr hwnd)
    {
        StringBuilder builder = new StringBuilder(512);
        int length = GetWindowTextW(hwnd, builder, builder.Capacity);
        if (length <= 0) return "";
        return builder.ToString();
    }

    public static string GetClassName(IntPtr hwnd)
    {
        StringBuilder builder = new StringBuilder(256);
        int length = GetClassNameW(hwnd, builder, builder.Capacity);
        if (length <= 0) return "";
        return builder.ToString();
    }

    public static string GetControlText(IntPtr hwnd)
    {
        StringBuilder builder = new StringBuilder(512);
        IntPtr result;
        IntPtr ok = SendMessageTimeoutW(hwnd, WM_GETTEXT, (IntPtr)builder.Capacity, builder, SMTO_ABORTIFHUNG, 1000, out result);
        if (ok == IntPtr.Zero) return "";
        return builder.ToString();
    }

    public static int GetWindowPid(IntPtr hwnd)
    {
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        return (int)pid;
    }

    public static IntPtr FindTopWindow(int pid, string className, string title, bool titlePrefix, bool visibleOnly)
    {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr hwnd, IntPtr lparam)
        {
            if (visibleOnly && !IsWindowVisible(hwnd)) return true;
            if (pid > 0)
            {
                uint windowPid;
                GetWindowThreadProcessId(hwnd, out windowPid);
                if ((int)windowPid != pid) return true;
            }
            if (!string.IsNullOrEmpty(className))
            {
                if (!string.Equals(GetClassName(hwnd), className, StringComparison.OrdinalIgnoreCase)) return true;
            }
            if (!string.IsNullOrEmpty(title))
            {
                string actual = GetWindowTitle(hwnd);
                if (titlePrefix)
                {
                    if (!actual.StartsWith(title, StringComparison.Ordinal)) return true;
                }
                else
                {
                    if (!string.Equals(actual, title, StringComparison.Ordinal)) return true;
                }
            }
            found = hwnd;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    public static IntPtr FindChildWindow(IntPtr parent, string className, string text, bool visibleOnly)
    {
        IntPtr found = IntPtr.Zero;
        EnumChildWindows(parent, delegate(IntPtr hwnd, IntPtr lparam)
        {
            if (visibleOnly && !IsWindowVisible(hwnd)) return true;
            if (!string.IsNullOrEmpty(className))
            {
                if (!string.Equals(GetClassName(hwnd), className, StringComparison.OrdinalIgnoreCase)) return true;
            }
            if (!string.IsNullOrEmpty(text))
            {
                if (!string.Equals(GetControlText(hwnd), text, StringComparison.Ordinal)) return true;
            }
            found = hwnd;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    public static bool ClickButton(IntPtr button)
    {
        return PostMessageW(button, BM_CLICK, IntPtr.Zero, IntPtr.Zero);
    }

    public static bool ClickDialogYes(IntPtr dialog)
    {
        IntPtr yes = GetDlgItem(dialog, IDYES);
        if (yes != IntPtr.Zero)
        {
            if (PostMessageW(yes, BM_CLICK, IntPtr.Zero, IntPtr.Zero)) return true;
        }
        return PostMessageW(dialog, WM_COMMAND, (IntPtr)IDYES, IntPtr.Zero);
    }

    public static bool CloseWindow(IntPtr hwnd)
    {
        return PostMessageW(hwnd, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
    }

    public static bool PostMessage(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam)
    {
        return PostMessageW(hwnd, message, wParam, lParam);
    }

    public static bool ForceForeground(IntPtr hwnd)
    {
        if (GetForegroundWindow() == hwnd) return true;
        ShowWindow(hwnd, SW_SHOWNORMAL);
        BringWindowToTop(hwnd);
        if (GetForegroundWindow() == hwnd) return true;
        SetForegroundWindow(hwnd);
        if (GetForegroundWindow() == hwnd) return true;
        IntPtr foreground = GetForegroundWindow();
        if (foreground != IntPtr.Zero)
        {
            uint foregroundPid;
            uint foregroundThread = GetWindowThreadProcessId(foreground, out foregroundPid);
            uint currentThread = GetCurrentThreadId();
            if (foregroundThread != 0 && foregroundThread != currentThread)
            {
                AttachThreadInput(currentThread, foregroundThread, true);
                SetForegroundWindow(hwnd);
                BringWindowToTop(hwnd);
                SetFocus(hwnd);
                AttachThreadInput(currentThread, foregroundThread, false);
                if (GetForegroundWindow() == hwnd) return true;
            }
        }
        keybd_event(0x12, 0, 0, UIntPtr.Zero);
        keybd_event(0x12, 0, 2, UIntPtr.Zero);
        SetForegroundWindow(hwnd);
        if (GetForegroundWindow() == hwnd) return true;
        SwitchToThisWindow(hwnd, true);
        return GetForegroundWindow() == hwnd;
    }
}
'@

function Get-SafeText {
    param([string]$Text, [string]$Secret, [int]$MaxLength = 160)
    if ($null -eq $Text) { return '' }
    $value = $Text
    if ($Secret) { $value = $value.Replace($Secret, '<redacted>') }
    $value = $value -replace '[A-Za-z]:\\[^\s"'']+', '<path>'
    $value = ($value -replace '\s+', ' ').Trim()
    if ($value.Length -gt $MaxLength) { $value = $value.Substring(0, $MaxLength) }
    return $value
}

function Get-FactString {
    $parts = @()
    foreach ($key in $script:Facts.Keys) {
        $value = $script:Facts[$key]
        if ($null -eq $value) { continue }
        $text = [string]$value
        if ($text -match '[\s"]') {
            $text = '"' + ($text -replace '"', "'") + '"'
        }
        $parts += ($key + '=' + $text)
    }
    return ($parts -join ' ')
}

function Set-Outcome {
    param([string]$Outcome, [string]$Reason, [int]$ExitCode)
    $script:Outcome = $Outcome
    $script:Reason = $Reason
    $script:ExitCode = $ExitCode
}

function Wait-TopWindow {
    param([int]$ProcessId, [string]$ClassName, [string]$Title, [bool]$TitlePrefix, [int]$TimeoutSeconds)
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while ([DateTime]::UtcNow -lt $deadline) {
        $hwnd = [ComGu5ProofNative]::FindTopWindow($ProcessId, $ClassName, $Title, $TitlePrefix, $true)
        if ($hwnd -ne [IntPtr]::Zero) { return $hwnd }
        Start-Sleep -Milliseconds 200
    }
    return [IntPtr]::Zero
}

function Wait-ChildButton {
    param([IntPtr]$Parent, [string]$Text, [int]$TimeoutSeconds)
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while ([DateTime]::UtcNow -lt $deadline) {
        $hwnd = [ComGu5ProofNative]::FindChildWindow($Parent, 'Button', $Text, $true)
        if ($hwnd -ne [IntPtr]::Zero) { return $hwnd }
        Start-Sleep -Milliseconds 200
    }
    return [IntPtr]::Zero
}

function Wait-WindowHidden {
    param([IntPtr]$Window, [int]$TimeoutSeconds)
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while ([DateTime]::UtcNow -lt $deadline) {
        if (-not [ComGu5ProofNative]::IsWindowVisible($Window)) { return $true }
        Start-Sleep -Milliseconds 200
    }
    return $false
}

function Wait-HostedPipe {
    param([int]$TimeoutSeconds)
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while ([DateTime]::UtcNow -lt $deadline) {
        try {
            $pipes = @([System.IO.Directory]::GetFiles('\\.\pipe\') |
                Where-Object { [System.IO.Path]::GetFileName($_) -match '^comgu5-[0-9a-f]{24}$' })
            if ($pipes.Count -gt 0) { return [string]$pipes[0] }
        } catch { }
        Start-Sleep -Milliseconds 200
    }
    return ''
}

function Add-HomeFailureFacts {
    try {
        $desktopProcs = @(Get-Process -Name ComGu5Desktop -ErrorAction SilentlyContinue)
        $script:Facts.home_desktop_procs = $desktopProcs.Count
        $index = 0
        foreach ($dp in $desktopProcs) {
            $index += 1
            if ($index -gt 2) { break }
            $script:Facts["home_desktop_windows_$index"] = (Get-SafeText ([ComGu5ProofNative]::DescribeProcessWindows($dp.Id)) $script:Password)
            $script:Facts["home_desktop_session_$index"] = [ComGu5ProofNative]::GetProcessSession($dp.Id)
            $script:Facts["home_desktop_alive_$index"] = [ComGu5ProofNative]::IsProcessAlive($dp.Id)
        }
    } catch { }
    try {
        $script:Facts.home_webview_procs = @(Get-Process -Name msedgewebview2 -ErrorAction SilentlyContinue).Count
    } catch { }
    try {
        $client = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
        $versions = @()
        foreach ($key in @(
            "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\$client",
            "HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$client",
            "HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$client")) {
            if (Test-Path -LiteralPath $key) {
                $pv = (Get-Item -LiteralPath $key -ErrorAction SilentlyContinue).GetValue('pv')
                if ($pv) { $versions += [string]$pv }
            }
        }
        $script:Facts.webview2_runtime = if ($versions.Count -gt 0) { ($versions -join ',') } else { 'absent' }
        $script:Facts.webview2_dir = (Test-Path -LiteralPath 'C:\Program Files (x86)\Microsoft\EdgeWebView\Application' -PathType Container)
    } catch { }
    try {
        $tempRoot = Join-Path $script:ProfileDirectory 'AppData\Local\Temp'
        $cacheDirs = @(Get-ChildItem -LiteralPath $tempRoot -Directory -Filter 'ComGu-native-home-*' -ErrorAction SilentlyContinue)
        $script:Facts.home_cache_dirs = $cacheDirs.Count
    } catch { }
    try {
        $since = (Get-Date).AddMinutes(-5)
        $events = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = $since } -MaxEvents 80 -ErrorAction SilentlyContinue |
            Where-Object { $_.ProviderName -match 'Application Error|Windows Error Reporting|\.NET Runtime' } | Select-Object -First 3)
        $texts = @()
        foreach ($ev in $events) {
            $msg = [string]$ev.Message
            if ($msg.Length -gt 160) { $msg = $msg.Substring(0, 160) }
            $texts += ($ev.ProviderName + '#' + $ev.Id + ':' + $msg)
        }
        if ($texts.Count -gt 0) { $script:Facts.home_events = (Get-SafeText ($texts -join ' | ') $script:Password 300) }
    } catch { }
}

function Add-CoreFailureFacts {
    try {
        if ($script:CoreProcess -ne [IntPtr]::Zero) {
            $early = [ComGu5ProofNative]::WaitProcess($script:CoreProcess, 0)
            if ($early -ge 0) { $script:Facts.core_early_exit = $early }
        }
        $script:Facts.core_alive = [ComGu5ProofNative]::IsProcessAlive($script:CorePid)
        $cp = Get-Process -Id $script:CorePid -ErrorAction SilentlyContinue
        if ($null -ne $cp) {
            $cpStates = @()
            foreach ($t in $cp.Threads) {
                $state = [string]$t.ThreadState
                $reason = ''
                if ($state -eq 'Wait') { try { $reason = [string]$t.WaitReason } catch { $reason = 'unknown' } }
                $cpStates += ($state + ':' + $reason)
            }
            $script:Facts.core_threads = (Get-SafeText ($cpStates -join ',') $script:Password)
            $script:Facts.core_waitchain = (Get-SafeText ([ComGu5ProofNative]::WaitChainSummary($script:CorePid)) $script:Password)
            $cpNames = @($cp.Modules | ForEach-Object { $_.ModuleName.ToLowerInvariant() })
            $cpModText = ($cpNames -join ',')
            if ($cpModText.Length -gt 260) { $cpModText = $cpModText.Substring(0, 260) }
            $script:Facts.core_modules = $cpModText
            $script:Facts.core_windows = (Get-SafeText ([ComGu5ProofNative]::DescribeProcessWindows($script:CorePid)) $script:Password)
            $script:Facts.core_desktop = [ComGu5ProofNative]::GetProcessDesktopName($script:CorePid)
        }
    } catch { }
}

function Invoke-RecordProbe {
    param([string]$OutName, [switch]$IncludeRuntime)
    $probeExe = Join-Path $script:StagingDirectory 'recordprobe.exe'
    $outPath = Join-Path $script:ProbeOutDirectory $OutName
    if (Test-Path -LiteralPath $outPath -PathType Leaf) { Remove-Item -LiteralPath $outPath -Force -ErrorAction SilentlyContinue }
    if (-not (Test-Path -LiteralPath $probeExe -PathType Leaf)) { return '' }
    $recordPath = Join-Path $script:StateDirectory '.v5-local-setup'
    $lockPath = Join-Path $script:StateDirectory '.v5-profile.lock'
    $pendingPath = Join-Path $script:StateDirectory '.v5-local-setup.pending'
    $command = '"' + $probeExe + '" "' + $recordPath + '" "' + $lockPath + '" "' + $pendingPath + '" "' + $outPath + '" "' + $script:StateDirectory + '"'
    if ($IncludeRuntime) { $command += ' snapshot' }
    try {
        $probe = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $probeExe, $command, $null, $true, (Join-Path $env:SystemRoot 'System32'))
        $exit = [ComGu5ProofNative]::WaitProcess($probe.hProcess, 15000)
        if ($exit -eq -1) { [void][ComGu5ProofNative]::TerminateProcess($probe.hProcess, 1) }
        [void][ComGu5ProofNative]::CloseHandle($probe.hProcess)
        if ($exit -ne 0) { return '' }
    } catch {
        return ''
    }
    if (-not (Test-Path -LiteralPath $outPath -PathType Leaf)) { return '' }
    try {
        return ([System.IO.File]::ReadAllText($outPath)).Trim()
    } catch {
        return ''
    }
}

function ConvertFrom-RecordProbe {
    param([string]$Text)
    $fields = @{}
    if ($Text) {
        foreach ($pair in ($Text -split ';')) {
            $kv = $pair -split '=', 2
            if ($kv.Length -eq 2) { $fields[$kv[0]] = $kv[1] }
        }
    }
    return $fields
}

# On the release job the already-built exact candidate CLI authenticates
# the installed Core under the same disposable standard user. The historical
# separate CI MSI build has no CLI and retains its existing native proof.
function Invoke-ProofStatus {
    if ($null -eq $script:ProofCli) { return $true }
    $cmd = '"' + $script:ProofCli + '" status --profile "' + $script:StateDirectory + '" --json'
    $probe = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $script:ProofCli, $cmd, $null, $true, (Join-Path $env:SystemRoot 'System32'))
    try {
        $code = [ComGu5ProofNative]::WaitProcess($probe.hProcess, 10000)
        if ($code -eq -1) { [void][ComGu5ProofNative]::TerminateProcess($probe.hProcess, 1) }
        return ($code -eq 0)
    } finally {
        [void][ComGu5ProofNative]::CloseHandle($probe.hProcess)
    }
}

function Invoke-PriorReleaseSetup {
    param([string]$Sid, [int]$SessionId, [string]$MsiExec)
    $script:Phase = 'upgrade_prior_artifact'
    $priorPath = Join-Path $script:StagingDirectory 'ComGu5-5.0.3.msi'
    $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
    if (-not (Test-Path -LiteralPath $curl -PathType Leaf)) {
        Set-Outcome 'NOT_RUN' 'pinned_prior_download_tool_unavailable' 0
        return $false
    }
    & $curl --proto '=https' --proto-redir '=https' --fail --location --silent --show-error --max-redirs 5 --max-time 90 --max-filesize 33402880 --output $priorPath 'https://github.com/Tanaboonnnnn/Com-gu/releases/download/comgu5-5.0.3/ComGu5.msi'
    if ($LASTEXITCODE -ne 0) {
        Set-Outcome 'NOT_RUN' 'pinned_prior_artifact_unavailable' 0
        return $false
    }
    $priorItem = Get-Item -LiteralPath $priorPath -Force
    if ($priorItem.PSIsContainer -or ($priorItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $priorItem.Length -ne 33402880 -or
        (Get-FileHash -Algorithm SHA256 -LiteralPath $priorPath).Hash.ToLowerInvariant() -cne
            'ddf24dbf1fbf71c436f8a94d71a276694339a149ea9b82a97bc186d9fcc78af8') {
        Set-Outcome 'FAIL' 'prior_artifact_identity_mismatch' 1
        return $false
    }
    $script:Facts.prior_msi_sha256 = 'ddf24dbf1fbf71c436f8a94d71a276694339a149ea9b82a97bc186d9fcc78af8'
    if ((Test-Path -LiteralPath $script:InstallDirectory) -or (Test-Path -LiteralPath $script:StateDirectory)) {
        Set-Outcome 'NOT_RUN' 'upgrade_disposable_user_not_fresh' 0
        return $false
    }
    $script:Phase = 'upgrade_prior_install'
    $priorCmd = '"' + $MsiExec + '" /i "' + $priorPath + '" /qn /norestart'
    $prior = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $MsiExec, $priorCmd, $null, $true, (Join-Path $env:SystemRoot 'System32'))
    try {
        if ([ComGu5ProofNative]::IsProcessElevated($prior.dwProcessId)) {
            [void][ComGu5ProofNative]::TerminateProcess($prior.hProcess, 1)
            Set-Outcome 'FAIL' 'prior_installer_elevated' 1
            return $false
        }
        $priorExit = [ComGu5ProofNative]::WaitProcess($prior.hProcess, 120000)
        if ($priorExit -eq -1) { [void][ComGu5ProofNative]::TerminateProcess($prior.hProcess, 1) }
    } finally {
        [void][ComGu5ProofNative]::CloseHandle($prior.hProcess)
    }
    $script:Facts.prior_msi_exit = $priorExit
    $oldCore = Join-Path $script:InstallDirectory 'ComGu5Core.exe'
    $oldDesktop = Join-Path $script:InstallDirectory 'ComGu5Desktop.exe'
    if ($priorExit -ne 0 -or (Test-Path -LiteralPath $oldCore) -or
        -not (Test-Path -LiteralPath $oldDesktop -PathType Leaf)) {
        Set-Outcome 'FAIL' 'prior_msi_install_unconfirmed' 1
        return $false
    }
    $script:Phase = 'upgrade_prior_setup'
    # Published 5.0.3 hosts Core in the installed Desktop executable. It
    # shows a transient native Setup consent window, then the actual Home.
    $priorCore = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $oldDesktop,
        ('"' + $oldDesktop + '"'), $null, $false, $script:InstallDirectory)
    $script:CoreProcess = $priorCore.hProcess
    $script:CorePid = $priorCore.dwProcessId
    # In the published 5.0.3, native first-owner Setup starts only after
    # Home receives genuine foreground focus. Do not drive the candidate
    # instead or start a synthetic Core. Keep the prior frame's own title.
    if ([ComGu5ProofNative]::GetProcessSid($script:CorePid) -cne $Sid -or
        [ComGu5ProofNative]::IsProcessElevated($script:CorePid) -or
        [ComGu5ProofNative]::GetProcessSession($script:CorePid) -ne $SessionId) {
        Set-Outcome 'FAIL' 'prior_home_owner_unconfirmed' 1
        return $false
    }
    $priorHome = Wait-TopWindow $script:CorePid $null 'ComGu 5' $false 20
    if ($priorHome -eq [IntPtr]::Zero) {
        Set-Outcome 'FAIL' 'prior_hosted_home_window_missing' 1
        return $false
    }
    if (-not [ComGu5ProofNative]::ForceForeground($priorHome)) {
        Start-Sleep -Milliseconds 500
        if (-not [ComGu5ProofNative]::ForceForeground($priorHome)) {
            Set-Outcome 'NOT_RUN' 'prior_home_foreground_unavailable' 0
            return $false
        }
    }
    $h = Wait-TopWindow $script:CorePid $null 'ComGu 5 Native Core' $true 20
    if ($h -eq [IntPtr]::Zero -or [ComGu5ProofNative]::GetProcessSid($script:CorePid) -cne $Sid -or
        [ComGu5ProofNative]::IsProcessElevated($script:CorePid) -or
        [ComGu5ProofNative]::GetProcessSession($script:CorePid) -ne $SessionId) {
        Set-Outcome 'FAIL' 'prior_core_window_or_owner_unconfirmed' 1
        return $false
    }
    $script:CoreWindow = $h
    if (-not [ComGu5ProofNative]::ForceForeground($h)) {
        Set-Outcome 'NOT_RUN' 'prior_setup_foreground_unavailable' 0
        return $false
    }
    $button = Wait-ChildButton $h 'Set up ComGu 5...' 20
    if ($button -eq [IntPtr]::Zero -or -not [ComGu5ProofNative]::ClickButton($button)) {
        Set-Outcome 'FAIL' 'prior_setup_button_unavailable' 1
        return $false
    }
    $dialog = Wait-TopWindow $script:CorePid '#32770' 'ComGu 5 setup' $false 10
    if ($dialog -eq [IntPtr]::Zero) {
        Set-Outcome 'FAIL' 'prior_setup_confirmation_missing' 1
        return $false
    }
    [void][ComGu5ProofNative]::ClickDialogYes($dialog)
    $setupHidden = Wait-WindowHidden $h 10
    $priorHomeWindow = Wait-TopWindow $script:CorePid $null 'ComGu 5' $false 20
    # Verify the same actual 5.0.3 hosted process, authenticated local
    # status and committed owner state. No new record is seeded.
    if (-not $setupHidden -or $priorHomeWindow -eq [IntPtr]::Zero -or
        -not [ComGu5ProofNative]::IsWindowVisible($priorHomeWindow) -or
        -not (Wait-HostedPipe 20) -or -not (Invoke-ProofStatus)) {
        Set-Outcome 'FAIL' 'prior_core_setup_runtime_unconfirmed' 1
        return $false
    }
    [void][ComGu5ProofNative]::CloseWindow($priorHomeWindow)
    $priorCoreExit = [ComGu5ProofNative]::WaitProcess($script:CoreProcess, 15000)
    if ($priorCoreExit -ne 0) {
        Set-Outcome 'FAIL' 'prior_core_clean_stop_unconfirmed' 1
        return $false
    }
    [void][ComGu5ProofNative]::CloseHandle($script:CoreProcess)
    $script:CoreProcess = [IntPtr]::Zero
    $script:CorePid = 0
    $script:CoreWindow = [IntPtr]::Zero
    $priorFields = ConvertFrom-RecordProbe (Invoke-RecordProbe 'upgrade-before.txt' -IncludeRuntime)
    if ($priorFields.ContainsKey('error') -or $priorFields['defaults'] -ne '1' -or $priorFields['pending'] -ne '0' -or
        $priorFields['sha256'] -cnotmatch '\A[a-f0-9]{64}\z' -or
        $priorFields['control'] -cnotmatch '\A[a-f0-9]{64}\z' -or
        $priorFields['routes'] -cnotmatch '\A[a-f0-9]{64}\z' -or
        $priorFields['core_route'] -cnotmatch '\A[a-f0-9]{64}\z' -or
        $priorFields['desktop_route'] -cnotmatch '\A[a-f0-9]{64}\z' -or
        $priorFields['jobs'] -cnotmatch '\A[a-f0-9]{64}\z') {
        Set-Outcome 'FAIL' 'prior_real_profile_snapshot_unconfirmed' 1
        return $false
    }
    # Keep synthetic credential hashes only in private proof state, never
    # print them in public facts or write them into release artifacts.
    $script:PriorState = $priorFields
    $script:Facts.prior_real_setup = 'PASS'
    return $true
}

function Invoke-Cleanup {
    try {
        if ($script:DesktopPid -gt 0 -and [ComGu5ProofNative]::IsProcessAlive($script:DesktopPid)) {
            $handle = [ComGu5ProofNative]::OpenProcessForTerminate($script:DesktopPid)
            if ($handle -ne [IntPtr]::Zero) {
                [void][ComGu5ProofNative]::TerminateProcess($handle, 1)
                [void][ComGu5ProofNative]::CloseHandle($handle)
            }
        }
    } catch { }
    try {
        if ($script:CoreProcess -ne [IntPtr]::Zero) {
            [void][ComGu5ProofNative]::TerminateProcess($script:CoreProcess, 1)
            [void][ComGu5ProofNative]::CloseHandle($script:CoreProcess)
            $script:CoreProcess = [IntPtr]::Zero
        } elseif ($script:CorePid -gt 0 -and [ComGu5ProofNative]::IsProcessAlive($script:CorePid)) {
            $handle = [ComGu5ProofNative]::OpenProcessForTerminate($script:CorePid)
            if ($handle -ne [IntPtr]::Zero) {
                [void][ComGu5ProofNative]::TerminateProcess($handle, 1)
                [void][ComGu5ProofNative]::CloseHandle($handle)
            }
        }
    } catch { }
    try {
        if ($script:UserCreated) {
            $net = Join-Path $env:SystemRoot 'System32\net.exe'
            & $net user $script:UserName /delete 2>&1 | Out-Null
        }
    } catch { }
    try {
        if ($null -ne $script:OriginalErrorMode) {
            Set-ItemProperty -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\Windows' -Name ErrorMode -Value $script:OriginalErrorMode -Type DWord -ErrorAction SilentlyContinue
        }
    } catch { }
    try {
        if ($null -ne $script:OriginalInstallerKey) {
            $installerKey = 'HKLM:\Software\Policies\Microsoft\Windows\Installer'
            if ($script:OriginalInstallerKey) {
                if ($null -ne $script:OriginalDisableMsi) {
                    Set-ItemProperty -LiteralPath $installerKey -Name DisableMSI -Value $script:OriginalDisableMsi -Type DWord -ErrorAction SilentlyContinue
                } else {
                    Remove-ItemProperty -LiteralPath $installerKey -Name DisableMSI -ErrorAction SilentlyContinue
                }
            } else {
                Remove-Item -LiteralPath $installerKey -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    } catch { }
}

function Invoke-Proof {
    $script:Phase = 'context'
    if (-not ($env:RUNNER_OS -ceq 'Windows' -and $env:RUNNER_ARCH -ceq 'X64' -and [Environment]::Is64BitProcess -and
        $env:GITHUB_ACTIONS -ceq 'true' -and $env:RUNNER_ENVIRONMENT -ceq 'github-hosted' -and
        $env:GITHUB_REPOSITORY -ceq 'Tanaboonnnnn/Com-gu' -and $env:GITHUB_REF -ceq 'refs/heads/rewrite/v5-native' -and
        $env:GITHUB_EVENT_NAME -ceq 'workflow_dispatch' -and $env:GITHUB_RUN_ATTEMPT -ceq '1' -and
        $env:GITHUB_JOB -ceq 'v5-windows-core-link-only' -and $env:GITHUB_SHA -cmatch '\A[a-f0-9]{40}\z' -and
        $env:GITHUB_WORKFLOW_SHA -ceq $env:GITHUB_SHA -and
        $env:COMGU_WINDOWS_PRODUCT_MSI_SELECTOR -ceq ('product-msi:' + $env:GITHUB_SHA))) {
        Set-Outcome 'NOT_RUN' 'job_context_not_qualified' 0
        return
    }

    $script:Phase = 'msi_stage'
    $pattern = 'comgu-v5-product-' + $env:GITHUB_RUN_ID + '-a1-*'
    $stages = @(Get-ChildItem -LiteralPath $env:RUNNER_TEMP -Directory -Filter $pattern -Force -ErrorAction SilentlyContinue)
    if ($stages.Count -ne 1) {
        Set-Outcome 'NOT_RUN' 'same_job_msi_stage_not_unique' 0
        return
    }
    $msiPath = Join-Path $stages[0].FullName 'msi-work\ComGu5.msi'
    $msiItem = Get-Item -LiteralPath $msiPath -Force -ErrorAction SilentlyContinue
    if ($null -eq $msiItem -or $msiItem.PSIsContainer -or
        ($msiItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $msiItem.Length -lt 1MB -or $msiItem.Length -gt 65MB) {
        Set-Outcome 'NOT_RUN' 'same_job_msi_not_qualified' 0
        return
    }
    $msiHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $msiPath).Hash.ToLowerInvariant()
    $script:Facts.msi_bytes = $msiItem.Length
    $script:Facts.msi_sha256 = $msiHash
    $releaseCopy = Join-Path $env:RUNNER_TEMP 'comgu5-release\windows-x64\ComGu5.msi'
    if (Test-Path -LiteralPath $releaseCopy -PathType Leaf) {
        $releaseItem = Get-Item -LiteralPath $releaseCopy -Force
        if (($releaseItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $releaseItem.Length -ne $msiItem.Length -or
            (Get-FileHash -Algorithm SHA256 -LiteralPath $releaseCopy).Hash.ToLowerInvariant() -cne $msiHash) {
            Set-Outcome 'FAIL' 'release_copy_identity_mismatch' 1
            return
        }
        $script:Facts.exact_release_copy = $true
    } else {
        $script:Facts.exact_release_copy = $false
    }

    $script:Phase = 'host_qualification'
    $principal = New-Object System.Security.Principal.WindowsPrincipal([System.Security.Principal.WindowsIdentity]::GetCurrent())
    $isAdmin = $principal.IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)
    $sessionId = [ComGu5ProofNative]::GetCurrentSession()
    $consoleId = [ComGu5ProofNative]::GetConsoleSessionId()
    $remoteSession = [ComGu5ProofNative]::GetSystemMetrics(0x1000)
    $remoteControl = [ComGu5ProofNative]::GetSystemMetrics(0x2001)
    $interactive = [Environment]::UserInteractive
    $inputDesktop = [ComGu5ProofNative]::InputDesktopAvailable()
    $script:Facts.host_admin = $isAdmin
    $script:Facts.session_id = $sessionId
    $script:Facts.console_session_id = $consoleId
    $script:Facts.remote_session = $remoteSession
    $script:Facts.remote_control = $remoteControl
    $script:Facts.user_interactive = $interactive
    $script:Facts.input_desktop = $inputDesktop
    if (-not $isAdmin -or $sessionId -le 0 -or $sessionId -ne $consoleId -or $remoteSession -ne 0 -or
        $remoteControl -ne 0 -or -not $interactive -or -not $inputDesktop) {
        Set-Outcome 'NOT_RUN' 'hosted_session_not_console_interactive' 0
        return
    }

    $script:Facts.debug_privilege = [ComGu5ProofNative]::EnableDebugPrivilege()

    $script:Phase = 'error_mode'
    try {
        $errorModeKey = 'HKLM:\SYSTEM\CurrentControlSet\Control\Windows'
        $currentErrorMode = (Get-ItemProperty -LiteralPath $errorModeKey -Name ErrorMode -ErrorAction SilentlyContinue).ErrorMode
        $script:OriginalErrorMode = $currentErrorMode
        Set-ItemProperty -LiteralPath $errorModeKey -Name ErrorMode -Value 2 -Type DWord -ErrorAction Stop
        $script:Facts.error_mode = 'set'
    } catch {
        $script:Facts.error_mode = 'failed'
    }

    $script:Phase = 'installer_policy'
    try {
        $installerKey = 'HKLM:\Software\Policies\Microsoft\Windows\Installer'
        $hadInstallerKey = Test-Path -LiteralPath $installerKey
        $beforeDisableMsi = $null
        if ($hadInstallerKey) {
            $beforeDisableMsi = (Get-ItemProperty -LiteralPath $installerKey -Name DisableMSI -ErrorAction SilentlyContinue).DisableMSI
        }
        $script:OriginalInstallerKey = $hadInstallerKey
        $script:OriginalDisableMsi = $beforeDisableMsi
        if (-not $hadInstallerKey) { $null = New-Item -Path $installerKey -Force -ErrorAction Stop }
        Set-ItemProperty -LiteralPath $installerKey -Name DisableMSI -Value 0 -Type DWord -ErrorAction Stop
        if ($hadInstallerKey -and $null -ne $beforeDisableMsi) {
            $script:Facts.installer_policy_before = 'DisableMSI=' + $beforeDisableMsi
        } elseif ($hadInstallerKey) {
            $script:Facts.installer_policy_before = 'key_only'
        } else {
            $script:Facts.installer_policy_before = 'absent'
        }
        $script:Facts.installer_policy = 'DisableMSI=0'
    } catch {
        $script:Facts.installer_policy = 'failed'
    }

    $script:Phase = 'profile_handler'
    $handlerClsid = 'D63AA156-D534-4BAC-9BF1-55359CF5EC30'
    $profileRoot = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileNotification'
    $removedHandlers = 0
    try {
        $handlerKeys = @(Get-ChildItem -LiteralPath $profileRoot -ErrorAction Stop)
        foreach ($key in $handlerKeys) {
            $match = $key.PSChildName -like ('*' + $handlerClsid + '*')
            if (-not $match) {
                foreach ($name in $key.GetValueNames()) {
                    if ("$($key.GetValue($name))" -like ('*' + $handlerClsid + '*')) { $match = $true; break }
                }
            }
            if ($match) {
                Remove-Item -LiteralPath $key.PSPath -Recurse -Force -ErrorAction Stop
                $removedHandlers++
            }
        }
        $script:Facts.sync_center_handler = if ($removedHandlers -gt 0) { 'removed' } else { 'absent' }
    } catch {
        $script:Facts.sync_center_handler = 'failed'
    }

    $script:Phase = 'standard_user'
    $alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789'
    $symbols = '-_.'
    $bytes = New-Object byte[] 24
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try { $rng.GetBytes($bytes) } finally { $rng.Dispose() }
    $chars = New-Object System.Collections.Generic.List[char]
    for ($i = 0; $i -lt 20; $i++) { $chars.Add($alphabet[$bytes[$i] % $alphabet.Length]) }
    for ($i = 20; $i -lt 24; $i++) { $chars.Add($symbols[$bytes[$i] % $symbols.Length]) }
    $chars.Add('A')
    $chars.Add('a')
    $chars.Add('7')
    $script:Password = -join $chars
    $userExit = 1
    $localUser = Get-Command New-LocalUser -ErrorAction SilentlyContinue
    if ($null -ne $localUser) {
        try {
            $secure = ConvertTo-SecureString $script:Password -AsPlainText -Force
            $null = New-LocalUser -Name $script:UserName -Password $secure -PasswordNeverExpires -AccountNeverExpires -ErrorAction Stop
            $userExit = 0
            $script:Facts.standard_user_method = 'New-LocalUser'
        } catch {
            $script:Facts.local_user_error = (Get-SafeText $_.Exception.Message $script:Password)
        }
    }
    if ($userExit -ne 0) {
        $net = Join-Path $env:SystemRoot 'System32\net.exe'
        $userOutput = (& $net user $script:UserName $script:Password /add /passwordchg:no /passwordreq:yes /active:yes 2>&1) -join ' '
        $userExit = $LASTEXITCODE
        if ($userExit -ne 0) {
            $script:Facts.standard_user_exit = $userExit
            $script:Facts.standard_user_output = (Get-SafeText $userOutput $script:Password)
        } else {
            $script:Facts.standard_user_method = 'net_user'
        }
    }
    if ($userExit -ne 0) {
        Set-Outcome 'NOT_RUN' 'standard_user_create_failed' 0
        return
    }
    $script:UserCreated = $true
    $net = Join-Path $env:SystemRoot 'System32\net.exe'
    $account = New-Object System.Security.Principal.NTAccount($env:COMPUTERNAME, $script:UserName)
    $sid = $account.Translate([System.Security.Principal.SecurityIdentifier]).Value
    $adminMembers = (& $net localgroup Administrators 2>&1) -join "`n"
    if ($adminMembers -match ('\b' + [regex]::Escape($script:UserName) + '\b')) {
        Set-Outcome 'FAIL' 'standard_user_is_administrator' 1
        return
    }
    $userMembers = (& $net localgroup Users 2>&1) -join "`n"
    if ($userMembers -match ('\b' + [regex]::Escape($script:UserName) + '\b')) {
        $script:Facts.standard_user_users_group = 'present'
    } else {
        $addOutput = (& $net localgroup Users $script:UserName /add 2>&1) -join ' '
        if ($LASTEXITCODE -eq 0) {
            $script:Facts.standard_user_users_group = 'added'
        } else {
            $script:Facts.standard_user_users_group = 'failed'
            $script:Facts.standard_user_users_output = (Get-SafeText $addOutput $script:Password)
        }
    }
    $script:Facts.standard_user = 'created'
    $script:Facts.standard_user_admin = $false

    $script:Phase = 'desktop_acl'
    try {
        [ComGu5ProofNative]::GrantDesktopAccess($sid)
    } catch {
        $script:Facts.desktop_acl_error = $_.Exception.GetType().Name
        Set-Outcome 'NOT_RUN' 'desktop_acl_grant_failed' 0
        return
    }
    $script:Facts.desktop_acl = 'granted'

    $script:Phase = 'msi_stage_copy'
    if (-not (Test-Path -LiteralPath $script:StagingDirectory)) {
        $null = New-Item -ItemType Directory -Path $script:StagingDirectory -Force
    }
    $stageMsi = Join-Path $script:StagingDirectory 'ComGu5.msi'
    Copy-Item -LiteralPath $msiPath -Destination $stageMsi -Force
    $stageHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $stageMsi).Hash.ToLowerInvariant()
    if ($stageHash -cne $msiHash) {
        Set-Outcome 'FAIL' 'staged_msi_hash_changed' 1
        return
    }
    $icacls = Join-Path $env:SystemRoot 'System32\icacls.exe'
    & $icacls $script:StagingDirectory /grant ('*' + $sid + ':(OI)(CI)(RX)') /Q | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Set-Outcome 'NOT_RUN' 'staging_acl_failed' 0
        return
    }
    $script:ProbeOutDirectory = Join-Path $script:StagingDirectory 'out'
    $null = New-Item -ItemType Directory -Path $script:ProbeOutDirectory -Force
    & $icacls $script:ProbeOutDirectory /grant ('*' + $sid + ':(OI)(CI)(M)') /Q | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Set-Outcome 'NOT_RUN' 'staging_acl_failed' 0
        return
    }

    if ($script:Facts.exact_release_copy) {
        $sourceCli = Join-Path $env:RUNNER_TEMP 'comgu5-cli-build\release\comgu-v5-cli-foundation.exe'
        $cliItem = Get-Item -LiteralPath $sourceCli -Force -ErrorAction SilentlyContinue
        if ($null -eq $cliItem -or $cliItem.PSIsContainer -or
            ($cliItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            Set-Outcome 'NOT_RUN' 'exact_release_cli_unavailable' 0
            return
        }
        $script:ProofCli = Join-Path $script:StagingDirectory 'comgu-status.exe'
        Copy-Item -LiteralPath $sourceCli -Destination $script:ProofCli
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $sourceCli).Hash -cne
            (Get-FileHash -Algorithm SHA256 -LiteralPath $script:ProofCli).Hash) {
            Set-Outcome 'FAIL' 'release_cli_stage_hash_mismatch' 1
            return
        }
    } elseif ($UpgradeFrom501) {
        Set-Outcome 'NOT_RUN' 'exact_release_copy_required_for_upgrade' 0
        return
    }

    $script:Phase = 'msi_install'
    $probe = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, (Join-Path $env:SystemRoot 'System32\cmd.exe'), '"' + (Join-Path $env:SystemRoot 'System32\cmd.exe') + '" /c exit 0', $null, $true, (Join-Path $env:SystemRoot 'System32'))
    $profileDir = [ComGu5ProofNative]::GetHandleProfileDirectory($probe.hProcess)
    $cmdProbeExit = [ComGu5ProofNative]::WaitProcess($probe.hProcess, 15000)
    if ($cmdProbeExit -eq -1) { [void][ComGu5ProofNative]::TerminateProcess($probe.hProcess, 1) }
    $script:Facts.cmd_probe_exit = $cmdProbeExit
    [void][ComGu5ProofNative]::CloseHandle($probe.hProcess)
    if ($profileDir -and $profileDir.Length -gt 3 -and $profileDir.StartsWith('C:\Users\', [StringComparison]::OrdinalIgnoreCase)) {
        $script:ProfileDirectory = $profileDir
        $script:InstallDirectory = Join-Path $profileDir 'AppData\Local\ComGu5NativeProgram'
        $script:StateDirectory = Join-Path $profileDir 'AppData\Local\ComGu5NativeState'
        $script:Facts.profile_dir = 'resolved'
    } else {
        $script:Facts.profile_dir = 'default'
    }
    $msiLog = Join-Path $script:ProfileDirectory 'AppData\Local\Temp\comgu5-msi.log'
    $script:Facts.profile_temp_exists = (Test-Path -LiteralPath (Join-Path $script:ProfileDirectory 'AppData\Local\Temp') -PathType Container)
    $script:Facts.profile_dir_default = ($script:ProfileDirectory -ieq (Join-Path 'C:\Users' $script:UserName))
    $msiexec = Join-Path $env:SystemRoot 'System32\msiexec.exe'
    $probeJs = Join-Path $script:StagingDirectory 'comprobe.js'
    try {
        [System.IO.File]::WriteAllText($probeJs, 'WScript.Echo("COM_OK");' + "`r`n", [System.Text.Encoding]::ASCII)
    } catch { }
    $cscript = Join-Path $env:SystemRoot 'System32\cscript.exe'
    $comProbe = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $cscript, '"' + $cscript + '" //nologo //E:jscript "' + $probeJs + '"', $null, $true, (Join-Path $env:SystemRoot 'System32'))
    $comProbePid = $comProbe.dwProcessId
    $script:Facts.com_probe_exit = [ComGu5ProofNative]::WaitProcess($comProbe.hProcess, 15000)
    if ($script:Facts.com_probe_exit -eq -1) {
        try {
            $cp = Get-Process -Id $comProbePid -ErrorAction SilentlyContinue
            if ($null -ne $cp) {
                $cpStates = @()
                foreach ($t in $cp.Threads) {
                    $state = [string]$t.ThreadState
                    $reason = ''
                    if ($state -eq 'Wait') { try { $reason = [string]$t.WaitReason } catch { $reason = 'unknown' } }
                    $cpStates += ($state + ':' + $reason)
                }
                $script:Facts.com_probe_threads = (Get-SafeText ($cpStates -join ',') $script:Password)
                $script:Facts.com_probe_waitchain = (Get-SafeText ([ComGu5ProofNative]::WaitChainSummary($comProbePid)) $script:Password)
                $cpNames = @($cp.Modules | ForEach-Object { $_.ModuleName.ToLowerInvariant() })
                $cpModText = ($cpNames -join ',')
                if ($cpModText.Length -gt 240) { $cpModText = $cpModText.Substring(0, 240) }
                $script:Facts.com_probe_modules = $cpModText
            }
        } catch { }
        [void][ComGu5ProofNative]::TerminateProcess($comProbe.hProcess, 1)
    }
    [void][ComGu5ProofNative]::CloseHandle($comProbe.hProcess)
    try {
        $comProbe2 = [ComGu5ProofNative]::StartProcessEx($script:UserName, $script:Password, $cscript, '"' + $cscript + '" //nologo //E:jscript "' + $probeJs + '"', $null, $true, (Join-Path $env:SystemRoot 'System32'), 0)
        $script:Facts.com_probe_noprofile_exit = [ComGu5ProofNative]::WaitProcess($comProbe2.hProcess, 15000)
        if ($script:Facts.com_probe_noprofile_exit -eq -1) { [void][ComGu5ProofNative]::TerminateProcess($comProbe2.hProcess, 1) }
        [void][ComGu5ProofNative]::CloseHandle($comProbe2.hProcess)
    } catch {
        $script:Facts.com_probe_noprofile_exit = 'error'
    }
    try {
        $comProbe3 = [ComGu5ProofNative]::StartProcessWithToken($script:UserName, $script:Password, $cscript, '"' + $cscript + '" //nologo //E:jscript "' + $probeJs + '"', $null, $true, (Join-Path $env:SystemRoot 'System32'))
        $script:Facts.com_probe_token_exit = [ComGu5ProofNative]::WaitProcess($comProbe3.hProcess, 15000)
        if ($script:Facts.com_probe_token_exit -eq -1) { [void][ComGu5ProofNative]::TerminateProcess($comProbe3.hProcess, 1) }
        [void][ComGu5ProofNative]::CloseHandle($comProbe3.hProcess)
    } catch {
        $script:Facts.com_probe_token_exit = 'error'
    }
    $comInitSource = @'
using System;
using System.Runtime.InteropServices;
class ComInitProbe {
    [DllImport("ole32.dll")]
    static extern int CoInitializeEx(IntPtr pvReserved, uint dwCoInit);
    [DllImport("ole32.dll")]
    static extern void CoUninitialize();
    [STAThread]
    static int Main() {
        int hr = CoInitializeEx(IntPtr.Zero, 2);
        if (hr >= 0) CoUninitialize();
        return hr == 0 || hr == 1 ? 0 : 2;
    }
}
'@
    $csc = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
    if (Test-Path -LiteralPath $csc -PathType Leaf) {
        try {
            $comInitCs = Join-Path $script:StagingDirectory 'cominit.cs'
            $comInitExe = Join-Path $script:StagingDirectory 'cominit.exe'
            [System.IO.File]::WriteAllText($comInitCs, $comInitSource, [System.Text.Encoding]::ASCII)
            $compile = Start-Process -FilePath $csc -ArgumentList ('/nologo /out:"' + $comInitExe + '" "' + $comInitCs + '"') -Wait -PassThru -WindowStyle Hidden
            if ($compile.ExitCode -eq 0 -and (Test-Path -LiteralPath $comInitExe -PathType Leaf)) {
                $comInitProbe = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $comInitExe, '"' + $comInitExe + '"', $null, $true, (Join-Path $env:SystemRoot 'System32'))
                $script:Facts.com_init_probe_exit = [ComGu5ProofNative]::WaitProcess($comInitProbe.hProcess, 15000)
                if ($script:Facts.com_init_probe_exit -eq -1) { [void][ComGu5ProofNative]::TerminateProcess($comInitProbe.hProcess, 1) }
                [void][ComGu5ProofNative]::CloseHandle($comInitProbe.hProcess)
            } else {
                $script:Facts.com_init_probe_exit = 'compile_failed'
            }
        } catch {
            $script:Facts.com_init_probe_exit = 'error'
        }
    } else {
        $script:Facts.com_init_probe_exit = 'absent'
    }
    $recordProbeSource = @'
using System;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
class RecordProbe {
    static string Hash(byte[] bytes) {
        using (SHA256 sha = SHA256.Create()) {
            return BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant();
        }
    }
    static string HashFile(string path) {
        if (!File.Exists(path)) return "absent";
        var item = new FileInfo(path);
        if ((item.Attributes & FileAttributes.ReparsePoint) != 0 || item.Length > 64L * 1024 * 1024) throw new IOException();
        using (FileStream stream = File.OpenRead(path)) using (SHA256 sha = SHA256.Create()) {
            return BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "").ToLowerInvariant();
        }
    }
    static string RouteHash(string text, string key) {
        MatchCollection matches = Regex.Matches(text, "\\x22" + key + "\\x22\\s*:\\s*\\x22([A-Za-z0-9_-]{43})\\x22");
        if (matches.Count != 1) throw new IOException();
        return Hash(Encoding.ASCII.GetBytes(matches[0].Groups[1].Value));
    }
    static int Main(string[] args) {
        if (args.Length != 5 && (args.Length != 6 || args[5] != "snapshot")) return 2;
        string recordPath = args[0];
        string lockPath = args[1];
        string pendingPath = args[2];
        string outPath = args[3];
        string stateDir = args[4];
        StringBuilder sb = new StringBuilder();
        try {
            bool dirOk = Directory.Exists(stateDir);
            bool lockOk = File.Exists(lockPath);
            bool pendingOk = File.Exists(pendingPath);
            bool recordOk = File.Exists(recordPath);
            int length = -1;
            bool mark = false;
            bool defaults = false;
            string hash = "";
            if (recordOk) {
                byte[] bytes = File.ReadAllBytes(recordPath);
                length = bytes.Length;
                if (bytes.Length >= 16) {
                    mark = Encoding.ASCII.GetString(bytes, 0, 15) == "ComGu5.Local.V1" && bytes[15] == 0;
                }
                defaults = bytes.Length == 96 && mark && bytes[88] == 1 && bytes[89] == 0 && bytes[90] == 0 && bytes[91] == 0 &&
                    bytes[92] == 0 && bytes[93] == 0 && bytes[94] == 0 && bytes[95] == 0;
                using (SHA256 sha = SHA256.Create()) {
                    hash = BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant();
                }
            }
            sb.Append("dir=" + (dirOk ? 1 : 0));
            sb.Append(";lock=" + (lockOk ? 1 : 0));
            sb.Append(";pending=" + (pendingOk ? 1 : 0));
            sb.Append(";record=" + (recordOk ? 1 : 0));
            sb.Append(";bytes=" + length);
            sb.Append(";mark=" + (mark ? 1 : 0));
            sb.Append(";defaults=" + (defaults ? 1 : 0));
            sb.Append(";sha256=" + hash);
            if (args.Length == 6) {
                string routes = Path.Combine(stateDir, "mcp-routes.json");
                sb.Append(";control=" + HashFile(Path.Combine(stateDir, "control.token")));
                sb.Append(";routes=" + HashFile(routes));
                sb.Append(";settings=" + HashFile(Path.Combine(stateDir, "settings.json")));
                sb.Append(";jobs=" + HashFile(Path.Combine(stateDir, "v5-jobs.sqlite3")));
                if (new FileInfo(routes).Length > 1024) throw new IOException();
                string text = File.ReadAllText(routes);
                sb.Append(";core_route=" + RouteHash(text, "core"));
                sb.Append(";desktop_route=" + RouteHash(text, "desktop"));
            }
        } catch (Exception ex) {
            sb.Append("error=" + ex.GetType().Name);
        }
        File.WriteAllText(outPath, sb.ToString());
        return 0;
    }
}
'@
    $recordProbeExe = Join-Path $script:StagingDirectory 'recordprobe.exe'
    if (Test-Path -LiteralPath $csc -PathType Leaf) {
        try {
            $recordProbeCs = Join-Path $script:StagingDirectory 'recordprobe.cs'
            [System.IO.File]::WriteAllText($recordProbeCs, $recordProbeSource, [System.Text.Encoding]::ASCII)
            $recordCompile = Start-Process -FilePath $csc -ArgumentList ('/nologo /out:"' + $recordProbeExe + '" "' + $recordProbeCs + '"') -Wait -PassThru -WindowStyle Hidden
            if ($recordCompile.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $recordProbeExe -PathType Leaf)) {
                $script:Facts.record_probe = 'compile_failed'
            }
        } catch {
            $script:Facts.record_probe = 'compile_error'
        }
    } else {
        $script:Facts.record_probe = 'csc_absent'
    }
    if ($UpgradeFrom501 -and -not (Invoke-PriorReleaseSetup $sid $sessionId $msiexec)) { return }
    $missingMsi = Join-Path $script:StagingDirectory 'missing-probe.msi'
    $missingCommand = '"' + $msiexec + '" /i "' + $missingMsi + '" /qn /norestart'
    $missingProbe = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $msiexec, $missingCommand, $null, $true, (Join-Path $env:SystemRoot 'System32'))
    $script:Facts.missing_msi_probe_exit = [ComGu5ProofNative]::WaitProcess($missingProbe.hProcess, 15000)
    if ($script:Facts.missing_msi_probe_exit -eq -1) { [void][ComGu5ProofNative]::TerminateProcess($missingProbe.hProcess, 1) }
    [void][ComGu5ProofNative]::CloseHandle($missingProbe.hProcess)
    $msiCommand = '"' + $msiexec + '" /i "' + $stageMsi + '" /qn /norestart /l*v "' + $msiLog + '"'
    $msiService = Get-CimInstance -ClassName Win32_Service -Filter "Name='msiserver'" -ErrorAction SilentlyContinue
    if ($null -ne $msiService) {
        $script:Facts.msiserver_state = $msiService.State
        $script:Facts.msiserver_startmode = $msiService.StartMode
        if ($msiService.State -ne 'Running') {
            try {
                Start-Service -Name msiserver -ErrorAction Stop
                $script:Facts.msiserver_prestart = 'started'
            } catch {
                $script:Facts.msiserver_prestart = 'failed'
            }
        } else {
            $script:Facts.msiserver_prestart = 'already_running'
        }
    } else {
        $script:Facts.msiserver_state = 'absent'
    }
    $script:Facts.msi_mutex_before = [ComGu5ProofNative]::MutexState('Global\_MSIExecute')
    $install = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $msiexec, $msiCommand, $null, $true, (Join-Path $env:SystemRoot 'System32'))
    $installPid = $install.dwProcessId
    $script:Facts.msiexec_token_interactive = [ComGu5ProofNative]::TokenHasWellKnownGroup($installPid, 'S-1-5-4')
    $script:Facts.msiexec_token_users = [ComGu5ProofNative]::TokenHasWellKnownGroup($installPid, 'S-1-5-32-545')
    $installExit = -1
    $deadline = [DateTime]::UtcNow.AddSeconds(120)
    $startedAt = [DateTime]::UtcNow
    $seenServices = New-Object System.Collections.Generic.List[string]
    $seenWindows = ''
    $seenMutex = New-Object System.Collections.Generic.List[string]
    $logSeen = $false
    $clientThreads = ''
    $clientProcs = ''
    $consentSeen = $false
    while ([DateTime]::UtcNow -lt $deadline) {
        if (-not [ComGu5ProofNative]::IsProcessAlive($installPid)) {
            $installExit = [ComGu5ProofNative]::WaitProcess($install.hProcess, 0)
            break
        }
        $elapsed = ([DateTime]::UtcNow - $startedAt).TotalSeconds
        $svc = Get-Service -Name msiserver -ErrorAction SilentlyContinue
        if ($null -ne $svc) {
            $state = [string]$svc.Status
            if ($seenServices.Count -eq 0 -or $seenServices[$seenServices.Count - 1] -cne $state) { $seenServices.Add($state) }
        }
        $mutex = [ComGu5ProofNative]::MutexState('Global\_MSIExecute')
        if ($seenMutex.Count -eq 0 -or $seenMutex[$seenMutex.Count - 1] -cne $mutex) { $seenMutex.Add($mutex) }
        if (-not $logSeen -and (Test-Path -LiteralPath $msiLog -PathType Leaf)) { $logSeen = $true }
        $win = [ComGu5ProofNative]::DescribeProcessWindows($installPid)
        if ($win -and $win -cne $seenWindows) { $seenWindows = $win }
        if ($elapsed -ge 4 -and -not $clientThreads) {
            try {
                $client = Get-Process -Id $installPid -ErrorAction SilentlyContinue
                if ($null -ne $client) {
                    $states = @()
                    foreach ($t in $client.Threads) {
                        $state = [string]$t.ThreadState
                        $reason = ''
                        if ($state -eq 'Wait') { try { $reason = [string]$t.WaitReason } catch { $reason = 'unknown' } }
                        $states += ($state + ':' + $reason)
                    }
                    $clientThreads = ($states -join ',')
                    $script:Facts.msi_client_desktop = [ComGu5ProofNative]::GetProcessDesktopName($installPid)
                    $script:Facts.script_desktop = [ComGu5ProofNative]::GetCurrentDesktopName()
                    $script:Facts.msi_client_waitchain = (Get-SafeText ([ComGu5ProofNative]::WaitChainSummary($installPid)) $script:Password)
                    try {
                        $names = @($client.Modules | ForEach-Object { $_.ModuleName.ToLowerInvariant() })
                        $script:Facts.msi_client_modules = $names.Count
                        $script:Facts.msi_client_msi_dll = ($names -contains 'msi.dll')
                        $script:Facts.msi_client_rpcrt = ($names -contains 'rpcrt4.dll')
                        $script:Facts.msi_client_ole32 = ($names -contains 'ole32.dll')
                        $script:Facts.msi_client_combase = ($names -contains 'combase.dll')
                        $modText = ($names -join ',')
                        if ($modText.Length -gt 240) { $modText = $modText.Substring(0, 240) }
                        $script:Facts.msi_client_module_names = $modText
                    } catch { }
                }
            } catch { }
            try {
                $procs = @(Get-Process -Name msiexec -ErrorAction SilentlyContinue)
                $sessions = @()
                foreach ($proc in $procs) { $sessions += [string][ComGu5ProofNative]::GetProcessSession($proc.Id) }
                $clientProcs = ('count=' + $procs.Count + ';sessions=' + ($sessions -join ','))
                $clientInfo = Get-CimInstance -ClassName Win32_Process -Filter ('ProcessId=' + $installPid) -ErrorAction SilentlyContinue
                if ($null -ne $clientInfo -and $clientInfo.CommandLine) {
                    $script:Facts.msi_client_cmd = (Get-SafeText $clientInfo.CommandLine $script:Password)
                }
                foreach ($proc in $procs) {
                    if ([ComGu5ProofNative]::GetProcessSession($proc.Id) -eq 0) {
                        $svcInfo = Get-CimInstance -ClassName Win32_Process -Filter ('ProcessId=' + $proc.Id) -ErrorAction SilentlyContinue
                        if ($null -ne $svcInfo -and $svcInfo.CommandLine) {
                            $script:Facts.msi_service_cmd = (Get-SafeText $svcInfo.CommandLine $script:Password)
                        }
                    }
                }
            } catch { }
            try {
                if (@(Get-Process -Name consent -ErrorAction SilentlyContinue).Count -gt 0) { $consentSeen = $true }
            } catch { }
            try {
                $pids = @()
                foreach ($svcName in @('RpcSs', 'ProfSvc', 'DcomLaunch', 'SamSs', 'seclogon', 'services')) {
                    $info = Get-CimInstance -ClassName Win32_Service -Filter ("Name='" + $svcName + "'") -ErrorAction SilentlyContinue
                    if ($null -ne $info) { $pids += ($svcName + '=' + $info.ProcessId) }
                }
                $script:Facts.service_pids = ($pids -join ';')
            } catch { }
            try {
                foreach ($csr in @(Get-Process -Name csrss -ErrorAction SilentlyContinue)) {
                    if ([ComGu5ProofNative]::GetProcessSession($csr.Id) -eq $sessionId) {
                        $script:Facts.csrss_pid = $csr.Id
                        $script:Facts.csrss_cpu = [math]::Round($csr.CPU, 2)
                        $csrStates = @()
                        foreach ($t in $csr.Threads) {
                            $state = [string]$t.ThreadState
                            $reason = ''
                            if ($state -eq 'Wait') { try { $reason = [string]$t.WaitReason } catch { $reason = 'unknown' } }
                            $csrStates += ($state + ':' + $reason)
                        }
                        $csrSummary = ($csrStates -join ',')
                        if ($csrSummary.Length -gt 120) { $csrSummary = $csrSummary.Substring(0, 120) }
                        $script:Facts.csrss_threads = (Get-SafeText $csrSummary $script:Password)
                        $csrChain = [ComGu5ProofNative]::WaitChainAll($csr.Id)
                        if ($csrChain.Length -gt 240) { $csrChain = $csrChain.Substring(0, 240) }
                        $script:Facts.csrss_waitchain = $csrChain
                    }
                }
            } catch { }
            try {
                $sessionNames = @()
                foreach ($proc in @(Get-Process -ErrorAction SilentlyContinue)) {
                    if ($proc.Id -eq $PID) { continue }
                    if ([ComGu5ProofNative]::GetProcessSession($proc.Id) -eq $sessionId) {
                        $sessionNames += $proc.ProcessName
                    }
                }
                $sessionNames = @($sessionNames | Sort-Object -Unique)
                $sessionText = ($sessionNames -join ',')
                if ($sessionText.Length -gt 240) { $sessionText = $sessionText.Substring(0, 240) }
                $script:Facts.session_processes = $sessionText
            } catch { }
            try {
                $rpcSvc = Get-Service -Name RpcSs -ErrorAction SilentlyContinue
                $dcomSvc = Get-Service -Name DcomLaunch -ErrorAction SilentlyContinue
                $eptSvc = Get-Service -Name RpcEptMapper -ErrorAction SilentlyContinue
                $script:Facts.rpcss_status = if ($null -ne $rpcSvc) { [string]$rpcSvc.Status } else { 'absent' }
                $script:Facts.dcomlaunch_status = if ($null -ne $dcomSvc) { [string]$dcomSvc.Status } else { 'absent' }
                $script:Facts.rpceptmapper_status = if ($null -ne $eptSvc) { [string]$eptSvc.Status } else { 'absent' }
                $rpcInfo = Get-CimInstance -ClassName Win32_Service -Filter "Name='RpcSs'" -ErrorAction SilentlyContinue
                if ($null -ne $rpcInfo -and $rpcInfo.ProcessId -gt 0) {
                    $rpcProc = Get-Process -Id $rpcInfo.ProcessId -ErrorAction SilentlyContinue
                    if ($null -ne $rpcProc) {
                        $script:Facts.rpcss_cpu = [math]::Round($rpcProc.CPU, 2)
                        $rpcStates = @()
                        foreach ($t in $rpcProc.Threads) {
                            $state = [string]$t.ThreadState
                            $reason = ''
                            if ($state -eq 'Wait') { try { $reason = [string]$t.WaitReason } catch { $reason = 'unknown' } }
                            $rpcStates += ($state + ':' + $reason)
                        }
                        $rpcSummary = ($rpcStates -join ',')
                        if ($rpcSummary.Length -gt 120) { $rpcSummary = $rpcSummary.Substring(0, 120) }
                        $script:Facts.rpcss_threads = (Get-SafeText $rpcSummary $script:Password)
                    }
                }
                $profSvc = Get-Service -Name ProfSvc -ErrorAction SilentlyContinue
                $script:Facts.profsvc_status = if ($null -ne $profSvc) { [string]$profSvc.Status } else { 'absent' }
                $profInfo = Get-CimInstance -ClassName Win32_Service -Filter "Name='ProfSvc'" -ErrorAction SilentlyContinue
                if ($null -ne $profInfo -and $profInfo.ProcessId -gt 0) {
                    $profProc = Get-Process -Id $profInfo.ProcessId -ErrorAction SilentlyContinue
                    if ($null -ne $profProc) {
                        $script:Facts.profsvc_cpu = [math]::Round($profProc.CPU, 2)
                        $profStates = @()
                        foreach ($t in $profProc.Threads) {
                            $state = [string]$t.ThreadState
                            $reason = ''
                            if ($state -eq 'Wait') { try { $reason = [string]$t.WaitReason } catch { $reason = 'unknown' } }
                            $profStates += ($state + ':' + $reason)
                        }
                        $profSummary = ($profStates -join ',')
                        if ($profSummary.Length -gt 120) { $profSummary = $profSummary.Substring(0, 120) }
                        $script:Facts.profsvc_threads = (Get-SafeText $profSummary $script:Password)
                    }
                }
            } catch { }
        }
        Start-Sleep -Milliseconds 1000
    }
    $timedOut = ($installExit -eq -1)
    if ($timedOut) {
        [void][ComGu5ProofNative]::TerminateProcess($install.hProcess, 1)
    }
    [void][ComGu5ProofNative]::CloseHandle($install.hProcess)
    $script:Facts.msi_exit = $installExit
    if ($seenServices.Count -gt 0) { $script:Facts.msiserver_seen = ($seenServices -join '>') }
    if ($seenMutex.Count -gt 0) { $script:Facts.msi_mutex_seen = ($seenMutex -join '>') }
    if ($seenWindows) { $script:Facts.msi_windows = (Get-SafeText $seenWindows $script:Password) }
    if ($clientThreads) { $script:Facts.msi_client_threads = (Get-SafeText $clientThreads $script:Password) }
    if ($clientProcs) { $script:Facts.msi_procs_during = $clientProcs }
    if ($consentSeen) { $script:Facts.msi_consent_seen = $true }
    $script:Facts.msi_log_seen = $logSeen
    if ($installExit -ne 0) {
        $script:Facts.msi_timeout = $timedOut
        try {
            $procs = @(Get-Process -Name msiexec -ErrorAction SilentlyContinue)
            $sessions = @()
            $svcCpu = 0.0
            $svcThreads = ''
            $clientThreads = ''
            foreach ($proc in $procs) {
                $procSession = [ComGu5ProofNative]::GetProcessSession($proc.Id)
                $sessions += [string]$procSession
                $states = @()
                foreach ($t in $proc.Threads) {
                    $state = [string]$t.ThreadState
                    $reason = ''
                    if ($state -eq 'Wait') { try { $reason = [string]$t.WaitReason } catch { $reason = 'unknown' } }
                    $states += ($state + ':' + $reason)
                }
                $summary = ($states -join ',')
                if ($summary.Length -gt 120) { $summary = $summary.Substring(0, 120) }
                if ($procSession -eq 0) {
                    $svcCpu = [math]::Round($proc.CPU, 2)
                    $svcThreads = $summary
                    $svcWin = [ComGu5ProofNative]::DescribeProcessWindows($proc.Id)
                    if ($svcWin) { $script:Facts.msi_service_windows = (Get-SafeText $svcWin $script:Password) }
                } elseif ($proc.Id -eq $installPid) {
                    $clientThreads = $summary
                }
            }
            $script:Facts.msiexec_procs = ('count=' + $procs.Count + ';sessions=' + ($sessions -join ',') + ';svc_cpu=' + $svcCpu)
            if ($clientThreads) { $script:Facts.msi_client_threads = (Get-SafeText $clientThreads $script:Password) }
            if ($svcThreads) { $script:Facts.msi_service_threads = (Get-SafeText $svcThreads $script:Password) }
        } catch {
            $script:Facts.msiexec_procs = 'unknown'
        }
        try {
            $since = (Get-Date).AddMinutes(-5)
            $events = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = $since } -MaxEvents 80 -ErrorAction SilentlyContinue |
                Where-Object { $_.ProviderName -match 'MsiInstaller|Application Error|Windows Error Reporting|\.NET Runtime' } | Select-Object -First 3)
            $texts = @()
            foreach ($ev in $events) {
                $msg = [string]$ev.Message
                if ($msg.Length -gt 200) { $msg = $msg.Substring(0, 200) }
                $texts += ($ev.ProviderName + '#' + $ev.Id + ':' + $msg)
            }
            if ($texts.Count -gt 0) { $script:Facts.msi_events = (Get-SafeText ($texts -join ' | ') $script:Password 400) }
        } catch { }
        try {
            $policyNames = @()
            foreach ($policyKey in @('HKLM:\Software\Policies\Microsoft\Windows\Installer', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Policies\Installer')) {
                if (Test-Path -LiteralPath $policyKey) {
                    $props = Get-ItemProperty -LiteralPath $policyKey -ErrorAction SilentlyContinue
                    if ($null -ne $props) {
                        foreach ($prop in $props.PSObject.Properties) {
                            if ($prop.Name -notmatch '^PS') { $policyNames += ($prop.Name + '=' + $prop.Value) }
                        }
                    }
                }
            }
            if ($policyNames.Count -gt 0) { $script:Facts.installer_policy = (Get-SafeText ($policyNames -join ',') $script:Password 200) }
            else { $script:Facts.installer_policy = 'absent' }
        } catch { $script:Facts.installer_policy = 'error' }
        try {
            $since = (Get-Date).AddMinutes(-5)
            $events = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; StartTime = $since } -MaxEvents 80 -ErrorAction SilentlyContinue |
                Where-Object { $_.ProviderName -match 'Service Control Manager|DistributedCOM|RPC|User Profile Service' } | Select-Object -First 3)
            $texts = @()
            foreach ($ev in $events) {
                $msg = [string]$ev.Message
                if ($msg.Length -gt 100) { $msg = $msg.Substring(0, 100) }
                $texts += ($ev.ProviderName + ':' + $msg)
            }
            if ($texts.Count -gt 0) { $script:Facts.system_events = (Get-SafeText ($texts -join ' | ') $script:Password) }
        } catch { }
        if (Test-Path -LiteralPath $msiLog -PathType Leaf) {
            try {
                $logItem = Get-Item -LiteralPath $msiLog -Force
                $script:Facts.msi_log_bytes = $logItem.Length
                $logText = [System.IO.File]::ReadAllText($msiLog)
                $tail = if ($logText.Length -gt 800) { $logText.Substring($logText.Length - 800) } else { $logText }
                $script:Facts.msi_log_tail = (Get-SafeText $tail $script:Password)
                $picked = @()
                foreach ($line in ($logText -split "`r?`n")) {
                    if ($line -match 'Return value 3|Note: 1: 1402|Error |Installation success or error status|Rejecting|DisableMSI|DisableUserInstalls|ALLUSERS|MSIINSTALLPERUSER|InstallPrivileges|InstallScope|Package name|Product: |Product Code|MainEngineThread|Action ended|policy|Policy|LocalAppDataFolder|V5InstallDir') {
                        $picked += $line
                    }
                }
                $picked = @($picked | Select-Object -Last 12)
                if ($picked.Count -gt 0) {
                    $script:Facts.msi_log_excerpt = (Get-SafeText ($picked -join ' | ') $script:Password 420)
                }
            } catch {
                $script:Facts.msi_log_tail = 'unreadable'
            }
        } else {
            $script:Facts.msi_log_tail = 'absent'
        }
        $script:Facts.installed_core_exists = (Test-Path -LiteralPath (Join-Path $script:InstallDirectory 'ComGu5Core.exe') -PathType Leaf)
        $script:Facts.installed_desktop_exists = (Test-Path -LiteralPath (Join-Path $script:InstallDirectory 'ComGu5Desktop.exe') -PathType Leaf)
        $script:Facts.install_dir_exists = (Test-Path -LiteralPath $script:InstallDirectory -PathType Container)
        $script:Facts.state_dir_exists = (Test-Path -LiteralPath $script:StateDirectory -PathType Container)
        Set-Outcome 'FAIL' 'msi_install_failed' 1
        return
    }

    $script:Phase = 'installed_files'
    $desktopExe = Join-Path $script:InstallDirectory 'ComGu5Desktop.exe'
    $coreExe = Join-Path $script:InstallDirectory 'ComGu5Core.exe'
    $script:Facts.installed_core_exists = (Test-Path -LiteralPath $coreExe -PathType Leaf)
    $script:Facts.installed_desktop_exists = (Test-Path -LiteralPath $desktopExe -PathType Leaf)
    $item = Get-Item -LiteralPath $desktopExe -Force -ErrorAction SilentlyContinue
    if ($null -eq $item -or $item.PSIsContainer -or
        ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.Length -le 0) {
        Set-Outcome 'FAIL' 'installed_file_missing' 1
        return
    }
    if ($script:Facts.installed_core_exists) {
        Set-Outcome 'FAIL' 'unexpected_core_payload' 1
        return
    }
    $providerDirectory = Get-Item -LiteralPath (Join-Path $script:InstallDirectory 'provider') -Force
    if (!$providerDirectory.PSIsContainer -or ($providerDirectory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        Set-Outcome 'FAIL' 'installed_provider_directory_invalid' 1
        return
    }
    $expectedProvider = [Collections.Generic.HashSet[string]]::new(
        [string[]]@('tunnel-client.exe','cloudflared.exe','cloudflared-manifest.json','openai-provider-notices.txt'),
        [StringComparer]::Ordinal)
    foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($providerDirectory.FullName)) {
        if (!$expectedProvider.Remove([IO.Path]::GetFileName($entry))) {
            Set-Outcome 'FAIL' 'installed_provider_extra_payload' 1
            return
        }
    }
    if ($expectedProvider.Count -ne 0) {
        Set-Outcome 'FAIL' 'installed_provider_missing_payload' 1
        return
    }
    foreach ($role in @('ComGu5Desktop.exe', 'comgu-cua-driver.exe', 'provider\tunnel-client.exe', 'provider\cloudflared.exe', 'provider\cloudflared-manifest.json', 'provider\openai-provider-notices.txt')) {
        $installed = Get-Item -LiteralPath (Join-Path $script:InstallDirectory $role) -Force
        $staged = Get-Item -LiteralPath (Join-Path $stages[0].FullName ('msi-input\' + $role)) -Force
        if ($installed.PSIsContainer -or $staged.PSIsContainer -or
            ($installed.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            ($staged.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            $installed.Length -ne $staged.Length -or
            (Get-FileHash -Algorithm SHA256 -LiteralPath $installed.FullName).Hash -cne
                (Get-FileHash -Algorithm SHA256 -LiteralPath $staged.FullName).Hash) {
            Set-Outcome 'FAIL' 'installed_payload_differs_from_verified_stage' 1
            return
        }
    }
    $script:Facts.installed_exact_payloads = $true
    $desktopItem = Get-Item -LiteralPath $desktopExe -Force
    $script:Facts.installed_desktop_bytes = $desktopItem.Length
    $script:Facts.installed_desktop_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $desktopExe).Hash.ToLowerInvariant()
    $expectedOwner = $env:COMPUTERNAME + '\' + $script:UserName
    try {
        $desktopOwner = (Get-Acl -LiteralPath $desktopExe).Owner
        $script:Facts.installed_owner_matches = ($desktopOwner -ieq $expectedOwner)
    } catch {
        $script:Facts.installed_owner_matches = 'unknown'
    }

    $coreCommand = '"' + $desktopExe + '"'
    if ($UpgradeFrom501) {
        $afterInstall = ConvertFrom-RecordProbe (Invoke-RecordProbe 'upgrade-before-launch.txt' -IncludeRuntime)
        if ($afterInstall.ContainsKey('error')) {
            Set-Outcome 'FAIL' 'upgrade_private_state_unavailable' 1
            return
        }
        foreach ($field in @('sha256', 'control', 'routes', 'settings', 'jobs', 'core_route', 'desktop_route')) {
            if (-not $afterInstall.ContainsKey($field) -or $afterInstall[$field] -cne $script:PriorState[$field]) {
                Set-Outcome 'FAIL' 'upgrade_changed_private_state_before_launch' 1
                return
            }
        }
        $recordHash = $script:PriorState['sha256']
        $script:Facts.upgrade_package_state_preserved = 'PASS'
    } else {
    # Fresh must be genuinely absent after per-user MSI install, not a
    # preexisting profile that would legitimately bypass first-root Setup.
    $script:Phase = 'fresh_before_launch'
    $script:Facts.fresh_state_absent = -not (Test-Path -LiteralPath $script:StateDirectory)
    if (-not $script:Facts.fresh_state_absent) {
        Set-Outcome 'FAIL' 'fresh_state_precreated' 1
        return
    }
    $script:Phase = 'core_launch'
    $core = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $desktopExe, $coreCommand, $null, $false, $script:InstallDirectory)
    $script:CoreProcess = $core.hProcess
    $script:CorePid = $core.dwProcessId
    $hostedHwnd = Wait-TopWindow $script:CorePid $null 'ComGu' $false 20
    if ($hostedHwnd -eq [IntPtr]::Zero) {
        Add-CoreFailureFacts
        Add-HomeFailureFacts
        Set-Outcome 'FAIL' 'hosted_home_window_missing' 1
        return
    }
    $script:Facts.hosted_home_window = 'observed'
    $hostedForeground = [ComGu5ProofNative]::ForceForeground($hostedHwnd)
    if (-not $hostedForeground) {
        Start-Sleep -Milliseconds 500
        $hostedForeground = [ComGu5ProofNative]::ForceForeground($hostedHwnd)
    }
    $script:Facts.hosted_home_foreground = $hostedForeground
    $coreSid = [ComGu5ProofNative]::GetProcessSid($script:CorePid)
    $coreElevated = [ComGu5ProofNative]::IsProcessElevated($script:CorePid)
    $coreSession = [ComGu5ProofNative]::GetProcessSession($script:CorePid)
    $script:Facts.core_user_matches = ($coreSid -ceq $sid)
    $script:Facts.core_elevated = $coreElevated
    $script:Facts.core_session = $coreSession
    if ($coreSid -cne $sid -or $coreElevated -or $coreSession -ne $sessionId) {
        Set-Outcome 'FAIL' 'core_process_identity_mismatch' 1
        return
    }
    $coreHwnd = Wait-TopWindow $script:CorePid $null 'ComGu 5 Native Core' $true 20
    if ($coreHwnd -eq [IntPtr]::Zero) {
        Add-CoreFailureFacts
        if (-not $hostedForeground) {
            Set-Outcome 'NOT_RUN' 'hosted_home_foreground_unavailable' 0
        } else {
            Set-Outcome 'FAIL' 'core_window_missing' 1
        }
        return
    }
    $script:CoreWindow = $coreHwnd
    $script:Facts.core_window = 'observed'

    $script:Phase = 'core_foreground'
    $foreground = [ComGu5ProofNative]::ForceForeground($coreHwnd)
    if (-not $foreground) {
        Start-Sleep -Milliseconds 500
        $foreground = [ComGu5ProofNative]::ForceForeground($coreHwnd)
    }
    $script:Facts.core_foreground = $foreground

    $script:Phase = 'setup_button'
    $setupButton = Wait-ChildButton $coreHwnd 'Set up ComGu 5...' 20
    if ($setupButton -eq [IntPtr]::Zero) {
        $script:Facts.core_alive = [ComGu5ProofNative]::IsProcessAlive($script:CorePid)
        $script:Facts.core_foreground_now = ([ComGu5ProofNative]::GetForegroundWindow() -eq $coreHwnd)
        if (-not $script:Facts.core_foreground_now) {
            Set-Outcome 'NOT_RUN' 'core_window_foreground_unavailable' 0
        } else {
            Set-Outcome 'FAIL' 'setup_button_missing' 1
        }
        return
    }
    $script:Facts.setup_button = 'observed'

    $script:Phase = 'setup_confirm'
    $script:Facts.core_foreground_now = ([ComGu5ProofNative]::GetForegroundWindow() -eq $coreHwnd)
    $foregroundBeforeClick = [ComGu5ProofNative]::ForceForeground($coreHwnd)
    if (-not $foregroundBeforeClick) {
        Start-Sleep -Milliseconds 500
        $foregroundBeforeClick = [ComGu5ProofNative]::ForceForeground($coreHwnd)
    }
    $script:Facts.core_foreground_before_click = $foregroundBeforeClick
    if (-not $foregroundBeforeClick) {
        $script:Facts.core_alive = [ComGu5ProofNative]::IsProcessAlive($script:CorePid)
        $script:Facts.core_windows = (Get-SafeText ([ComGu5ProofNative]::DescribeProcessWindows($script:CorePid)) $script:Password)
        Set-Outcome 'NOT_RUN' 'core_window_foreground_unavailable' 0
        return
    }
    if (-not [ComGu5ProofNative]::ClickButton($setupButton)) {
        Set-Outcome 'FAIL' 'setup_button_click_failed' 1
        return
    }
    $dialog = Wait-TopWindow $script:CorePid '#32770' 'ComGu 5 setup' $false 10
    if ($dialog -eq [IntPtr]::Zero) {
        $script:Facts.core_alive = [ComGu5ProofNative]::IsProcessAlive($script:CorePid)
        $script:Facts.core_windows = (Get-SafeText ([ComGu5ProofNative]::DescribeProcessWindows($script:CorePid)) $script:Password)
        Set-Outcome 'FAIL' 'setup_confirm_dialog_missing' 1
        return
    }
    $script:Facts.setup_confirm_dialog = 'observed'
    [void][ComGu5ProofNative]::ClickDialogYes($dialog)
    $closed = $false
    $deadline = [DateTime]::UtcNow.AddSeconds(10)
    while ([DateTime]::UtcNow -lt $deadline) {
        if (-not [ComGu5ProofNative]::IsWindow($dialog)) { $closed = $true; break }
        Start-Sleep -Milliseconds 200
    }
    if (-not $closed) {
        [void][ComGu5ProofNative]::PostMessage($dialog, 0x0111, [IntPtr]6, [IntPtr]::Zero)
        $deadline = [DateTime]::UtcNow.AddSeconds(5)
        while ([DateTime]::UtcNow -lt $deadline) {
            if (-not [ComGu5ProofNative]::IsWindow($dialog)) { $closed = $true; break }
            Start-Sleep -Milliseconds 200
        }
    }
    if (-not $closed) {
        Set-Outcome 'FAIL' 'setup_confirm_dialog_stuck' 1
        return
    }
    $script:Facts.setup_confirm = 'yes'

    $script:Phase = 'setup_commit'
    $setupHidden = Wait-WindowHidden $coreHwnd 10
    $script:Facts.setup_window_hidden = $setupHidden
    if (-not $setupHidden) {
        Set-Outcome 'FAIL' 'setup_window_still_visible' 1
        return
    }
    $hostedHwnd = Wait-TopWindow $script:CorePid $null 'ComGu' $false 20
    if ($hostedHwnd -eq [IntPtr]::Zero) {
        Add-CoreFailureFacts
        Add-HomeFailureFacts
        Set-Outcome 'FAIL' 'hosted_home_window_missing' 1
        return
    }
    $hostedVisible = [ComGu5ProofNative]::IsWindowVisible($hostedHwnd)
    $script:Facts.hosted_home_visible = $hostedVisible
    if (-not $hostedVisible) {
        Set-Outcome 'FAIL' 'hosted_home_window_hidden' 1
        return
    }
    $hostedForeground = [ComGu5ProofNative]::ForceForeground($hostedHwnd)
    if (-not $hostedForeground) {
        Start-Sleep -Milliseconds 500
        $hostedForeground = [ComGu5ProofNative]::ForceForeground($hostedHwnd)
    }
    $script:Facts.hosted_home_foreground_after_setup = $hostedForeground
    $nativeVisibleAfterSetup = [ComGu5ProofNative]::FindTopWindow($script:CorePid, $null, 'ComGu 5 Native Core', $true, $true)
    $script:Facts.setup_native_window_visible = ($nativeVisibleAfterSetup -ne [IntPtr]::Zero)
    if ($nativeVisibleAfterSetup -ne [IntPtr]::Zero) {
        Set-Outcome 'FAIL' 'setup_native_window_still_visible' 1
        return
    }

    $script:Phase = 'hosted_pipe'
    $hostedPipe = Wait-HostedPipe 20
    $script:Facts.hosted_pipe = if ($hostedPipe) { 'observed' } else { 'missing' }
    if (-not $hostedPipe) {
        $script:Facts.core_windows = (Get-SafeText ([ComGu5ProofNative]::DescribeProcessWindows($script:CorePid)) $script:Password)
        Set-Outcome 'FAIL' 'hosted_pipe_missing' 1
        return
    }

    if (-not (Invoke-ProofStatus)) {
        Set-Outcome 'FAIL' 'fresh_authenticated_core_status_unavailable' 1
        return
    }
    if ($null -ne $script:ProofCli) { $script:Facts.fresh_authenticated_status = 'PASS' }
    $script:Phase = 'fresh_record'
    $recordProbeText = Invoke-RecordProbe 'record-fresh.txt'
    $recordFields = ConvertFrom-RecordProbe $recordProbeText
    $script:Facts.fresh_record_probe = (Get-SafeText $recordProbeText $script:Password 200)
    $recordHash = if ($recordFields.ContainsKey('sha256')) { [string]$recordFields['sha256'] } else { '' }
    $defaultsOk = ($recordFields['dir'] -eq '1') -and ($recordFields['lock'] -eq '1') -and ($recordFields['pending'] -eq '0') -and
        ($recordFields['record'] -eq '1') -and ($recordFields['bytes'] -eq '96') -and ($recordFields['mark'] -eq '1') -and
        ($recordFields['defaults'] -eq '1') -and ($recordHash -cmatch '\A[a-f0-9]{64}\z')
    $script:Facts.setup_record_bytes = if ($recordFields.ContainsKey('bytes')) { [string]$recordFields['bytes'] } else { 'absent' }
    $script:Facts.setup_record_mark = ($recordFields['mark'] -eq '1')
    $script:Facts.setup_record_defaults = ($recordFields['defaults'] -eq '1')
    $script:Facts.setup_record_sha256 = $recordHash
    if (-not $defaultsOk) {
        Set-Outcome 'FAIL' 'fresh_record_invalid' 1
        return
    }

    $script:Phase = 'close_hosted'
    $hostedHwnd = Wait-TopWindow $script:CorePid $null 'ComGu' $false 20
    if ($hostedHwnd -eq [IntPtr]::Zero) {
        Set-Outcome 'FAIL' 'hosted_home_window_missing' 1
        return
    }
    $nativeVisibleBeforeClose = [ComGu5ProofNative]::FindTopWindow($script:CorePid, $null, 'ComGu 5 Native Core', $true, $true)
    $script:Facts.close_native_window_visible = ($nativeVisibleBeforeClose -ne [IntPtr]::Zero)
    if ($nativeVisibleBeforeClose -ne [IntPtr]::Zero) {
        Set-Outcome 'FAIL' 'setup_native_window_still_visible' 1
        return
    }
    [void][ComGu5ProofNative]::CloseWindow($hostedHwnd)
    $coreExit = [ComGu5ProofNative]::WaitProcess($script:CoreProcess, 15000)
    [void][ComGu5ProofNative]::CloseHandle($script:CoreProcess)
    $script:CoreProcess = [IntPtr]::Zero
    $script:CoreWindow = [IntPtr]::Zero
    $script:Facts.core_exit = $coreExit
    if ($coreExit -ne 0) {
        Set-Outcome 'FAIL' 'core_close_failed' 1
        return
    }

    }
    $script:Phase = 'restart_launch'
    $core2 = [ComGu5ProofNative]::StartProcess($script:UserName, $script:Password, $desktopExe, $coreCommand, $null, $false, $script:InstallDirectory)
    $script:CoreProcess = $core2.hProcess
    $script:CorePid = $core2.dwProcessId
    $hostedHwnd2 = Wait-TopWindow $script:CorePid $null 'ComGu' $false 20
    if ($hostedHwnd2 -eq [IntPtr]::Zero) {
        Add-CoreFailureFacts
        Add-HomeFailureFacts
        Set-Outcome 'FAIL' 'restart_hosted_home_window_missing' 1
        return
    }
    if ([ComGu5ProofNative]::GetProcessSid($script:CorePid) -cne $sid -or
        [ComGu5ProofNative]::IsProcessElevated($script:CorePid) -or
        [ComGu5ProofNative]::GetProcessSession($script:CorePid) -ne $sessionId) {
        Set-Outcome 'FAIL' 'restart_owner_identity_mismatch' 1
        return
    }
    $script:Facts.restart_hosted_home_window = 'observed'
    $fg2 = [ComGu5ProofNative]::ForceForeground($hostedHwnd2)
    if (-not $fg2) {
        Start-Sleep -Milliseconds 500
        $fg2 = [ComGu5ProofNative]::ForceForeground($hostedHwnd2)
    }
    $script:Facts.restart_hosted_home_foreground = $fg2
    $restartPipe = Wait-HostedPipe 20
    $script:Facts.restart_hosted_pipe = if ($restartPipe) { 'observed' } else { 'missing' }
    if (-not $restartPipe) {
        $script:Facts.core_windows = (Get-SafeText ([ComGu5ProofNative]::DescribeProcessWindows($script:CorePid)) $script:Password)
        if (-not $fg2) {
            Set-Outcome 'NOT_RUN' 'restart_hosted_home_foreground_unavailable' 0
        } else {
            Set-Outcome 'FAIL' 'restart_hosted_pipe_missing' 1
        }
        return
    }
    if (-not (Invoke-ProofStatus)) {
        Set-Outcome 'FAIL' 'restart_authenticated_core_status_unavailable' 1
        return
    }
    if ($null -ne $script:ProofCli) { $script:Facts.restart_authenticated_status = 'PASS' }
    $nativeVisible2 = [ComGu5ProofNative]::FindTopWindow($script:CorePid, $null, 'ComGu 5 Native Core', $true, $true)
    $script:Facts.restart_native_window_visible = ($nativeVisible2 -ne [IntPtr]::Zero)
    if ($nativeVisible2 -ne [IntPtr]::Zero) {
        Set-Outcome 'FAIL' 'restart_native_window_visible' 1
        return
    }
    $setupOffered2 = $false
    $nativeAny2 = [ComGu5ProofNative]::FindTopWindow($script:CorePid, $null, 'ComGu 5 Native Core', $true, $false)
    if ($nativeAny2 -ne [IntPtr]::Zero) {
        $setupButton2 = [ComGu5ProofNative]::FindChildWindow($nativeAny2, 'Button', 'Set up ComGu 5...', $true)
        $setupOffered2 = ($setupButton2 -ne [IntPtr]::Zero)
    }
    $script:Facts.restart_setup_offered = $setupOffered2
    if ($setupOffered2) {
        Set-Outcome 'FAIL' 'restart_offered_setup_again' 1
        return
    }
    $recordProbeText2 = Invoke-RecordProbe 'record-restart.txt'
    $recordFields2 = ConvertFrom-RecordProbe $recordProbeText2
    $script:Facts.restart_record_probe = (Get-SafeText $recordProbeText2 $script:Password 200)
    $recordHash2 = if ($recordFields2.ContainsKey('sha256')) { [string]$recordFields2['sha256'] } else { '' }
    $recordUnchanged = ($recordHash2 -ceq $recordHash) -and ($recordHash2 -cmatch '\A[a-f0-9]{64}\z') -and
        ($recordFields2['defaults'] -eq '1') -and ($recordFields2['pending'] -eq '0')
    $script:Facts.restart_record_unchanged = $recordUnchanged
    if (-not $recordUnchanged) {
        Set-Outcome 'FAIL' 'restart_changed_setup_record' 1
        return
    }
    $hostedVisible2 = [ComGu5ProofNative]::IsWindowVisible($hostedHwnd2)
    $script:Facts.restart_hosted_home_visible = $hostedVisible2
    if (-not $hostedVisible2) {
        Set-Outcome 'FAIL' 'restart_hosted_home_window_hidden' 1
        return
    }
    [void][ComGu5ProofNative]::CloseWindow($hostedHwnd2)
    $coreExit2 = [ComGu5ProofNative]::WaitProcess($script:CoreProcess, 15000)
    [void][ComGu5ProofNative]::CloseHandle($script:CoreProcess)
    $script:CoreProcess = [IntPtr]::Zero
    $script:Facts.restart_core_exit = $coreExit2
    if ($coreExit2 -ne 0) {
        Set-Outcome 'FAIL' 'restart_core_close_failed' 1
        return
    }
    if ($UpgradeFrom501) {
        $afterReopen = ConvertFrom-RecordProbe (Invoke-RecordProbe 'upgrade-after-close.txt' -IncludeRuntime)
        if ($afterReopen.ContainsKey('error')) {
            Set-Outcome 'FAIL' 'upgrade_reopened_state_unavailable' 1
            return
        }
        foreach ($field in @('sha256', 'control', 'core_route', 'desktop_route')) {
            if (-not $afterReopen.ContainsKey($field) -or $afterReopen[$field] -cne $script:PriorState[$field]) {
                Set-Outcome 'FAIL' 'upgrade_owner_identity_changed_on_reopen' 1
                return
            }
        }
        if ($script:PriorState['settings'] -ne 'absent' -and $afterReopen['settings'] -cne $script:PriorState['settings']) {
            Set-Outcome 'FAIL' 'upgrade_existing_settings_changed' 1
            return
        }
        if ($afterReopen['jobs'] -cnotmatch '\A[a-f0-9]{64}\z') {
            Set-Outcome 'FAIL' 'upgrade_existing_store_unavailable' 1
            return
        }
        $script:Facts.upgrade_owner_state_preserved = 'PASS'
        # Existing old store survived the package and reopened. This fixture
        # does not claim migration of populated history or live providers.
        $script:Facts.populated_job_history = 'NOT_RUN'
    }
    Set-Outcome 'PASS' $null 0
}

try {
    Add-Type -TypeDefinition $nativeSource -Language CSharp | Out-Null
} catch {
    $label = if ($UpgradeFrom501) { 'WINDOWS_V501_UPGRADE_PROOF' } else { 'WINDOWS_FRESH_SETUP_PROOF' }
    Write-Output ($label + ' FAIL reason=native_helper_compile_failed')
    exit 1
}

try {
    Invoke-Proof
} catch {
    if ($null -eq $script:Outcome) {
        $script:Facts.exception_type = $_.Exception.GetType().Name
        Set-Outcome 'FAIL' 'unexpected_exception' 1
    }
} finally {
    Invoke-Cleanup
}

$label = if ($UpgradeFrom501) { 'WINDOWS_V501_UPGRADE_PROOF' } else { 'WINDOWS_FRESH_SETUP_PROOF' }
$line = $label + ' ' + $script:Outcome
if ($script:Reason) { $line += ' reason=' + $script:Reason }
if ($script:Outcome -eq 'FAIL') { $line += ' phase=' + $script:Phase }
$facts = Get-FactString
if ($facts) { $line += ' ' + $facts }
Write-Output $line
exit $script:ExitCode
