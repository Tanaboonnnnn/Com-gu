using System;
using System.Collections.Generic;
using System.IO;
using System.Diagnostics;
using System.Security.Cryptography;
using System.Threading;
using System.Threading.Tasks;
using System.Runtime.InteropServices;
using FILETIME = System.Runtime.InteropServices.ComTypes.FILETIME;
using System.Text;

public static class ComGuReadOnlyMsiEvidence
{
    const uint DONE = 259;
    const uint LIMIT = 136u * 1024 * 1024;

    [DllImport("msi.dll", CharSet=CharSet.Unicode, ExactSpelling=true), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiOpenDatabaseW(string file, IntPtr mode, out uint db);
    [DllImport("msi.dll", CharSet=CharSet.Unicode, ExactSpelling=true), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiDatabaseOpenViewW(uint db, string sql, out uint view);
    [DllImport("msi.dll"), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiViewExecute(uint view, uint parameters);
    [DllImport("msi.dll"), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiViewFetch(uint view, out uint record);
    [DllImport("msi.dll"), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiRecordGetFieldCount(uint record);
    [DllImport("msi.dll", CharSet=CharSet.Unicode, ExactSpelling=true), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiRecordGetStringW(uint record,uint field,StringBuilder buffer,ref uint count);
    [DllImport("msi.dll"), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiRecordReadStream(uint record, uint field, [Out] byte[] buffer, ref uint count);
    [DllImport("msi.dll", CharSet=CharSet.Unicode, ExactSpelling=true), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiGetSummaryInformationW(uint db,string path,uint updateCount,out uint info);
    [DllImport("msi.dll", CharSet=CharSet.Unicode, ExactSpelling=true), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiSummaryInfoGetPropertyW(uint info,uint property,out uint type,out int integer,out FILETIME time,StringBuilder buffer,ref uint count);
    [DllImport("msi.dll"), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern uint MsiCloseHandle(uint handle);

    static void Require(bool ok) { if (!ok) throw new InvalidDataException("Read-only MSI evidence refused."); }
    static void Ok(uint result) { Require(result == 0); }
    static void Close(uint h) { if (h != 0) MsiCloseHandle(h); }
    static uint Database(string path) {
        uint db;
        // MSIDBOPEN_READONLY is the null msiOpenDatabaseModeReadOnly value.
        Ok(MsiOpenDatabaseW(path, IntPtr.Zero, out db)); return db;
    }

    public static string[][] Rows(string path, string sql, int maxRows) {
        Require(maxRows >= 1 && maxRows <= 128 && sql.Length <= 384);
        uint db = Database(path), view=0;
        try {
            Ok(MsiDatabaseOpenViewW(db, sql, out view)); Ok(MsiViewExecute(view, 0));
            var rows = new List<string[]>();
            while (true) {
                uint record;
                uint status = MsiViewFetch(view, out record);
                if (status == DONE) break;
                Ok(status);
                try {
                    Require(rows.Count < maxRows);
                    uint fields = MsiRecordGetFieldCount(record);
                    Require(fields >= 1 && fields <= 8);
                    var row = new string[fields];
                    for (uint i=0;i<fields;i++) {
                        uint count=511; var value = new StringBuilder((int)count);
                        Ok(MsiRecordGetStringW(record,i+1,value,ref count));
                        row[i] = value.ToString();
                    }
                    rows.Add(row);
                } finally { Close(record); }
            }
            return rows.ToArray();
        } finally { Close(view); Close(db); }
    }

    public static string Summary(string path, uint property) {
        Require(property == 7 || property == 15);
        uint db=Database(path), sum=0;
        try {
            Ok(MsiGetSummaryInformationW(db, null, 0, out sum));
            uint count=127, type; int number; FILETIME time;
            var text=new StringBuilder((int)count);
            Ok(MsiSummaryInfoGetPropertyW(sum,property,out type,out number,out time,text,ref count));
            if (property == 15) { Require(type == 3); return number.ToString(System.Globalization.CultureInfo.InvariantCulture); }
            Require(type == 30 || type == 31); return text.ToString();
        } finally { Close(sum); Close(db); }
    }

    public static void WriteKnownCab(string path, string destination) {
        uint db=Database(path), view=0, record=0, additional=0;
        try {
            Ok(MsiDatabaseOpenViewW(db,"SELECT `Data` FROM `_Streams` WHERE `Name` = 'Rehearsal.cab'",out view));
            Ok(MsiViewExecute(view,0)); Ok(MsiViewFetch(view,out record)); Require(MsiRecordGetFieldCount(record)==1);
            var buffer=new byte[32768]; uint total=0;
            using (var file=new FileStream(destination,FileMode.CreateNew,FileAccess.Write,FileShare.None)) {
                while (true) {
                    uint n=(uint)buffer.Length; Ok(MsiRecordReadStream(record,1,buffer,ref n));
                    Require(n <= buffer.Length && n <= LIMIT-total);
                    if (n==0) break;
                    file.Write(buffer,0,(int)n); total += n;
                }
                Require(total > 0);
            }
            Require(MsiViewFetch(view,out additional)==DONE);
        } finally { Close(additional); Close(record); Close(view); Close(db); }
    }
}

public static class ComGuBoundedStockPackageTools
{
    sealed class Output
    {
        public long Count;
        public byte[] Data;
        public string Sha;
    }

    static async Task<Output> ReadBounded(Stream stream, long cap, bool capture, bool hashing, CancellationToken token)
    {
        long total = 0;
        var buffer = new byte[32768];
        using (var data = capture ? new MemoryStream() : null)
        using (var hash = hashing ? IncrementalHash.CreateHash(HashAlgorithmName.SHA256) : null)
        {
            while (true)
            {
                int len = (int)Math.Min(buffer.Length, cap - total + 1);
                int n = await stream.ReadAsync(buffer.AsMemory(0, len), token);
                if (n == 0) break;
                if (n > cap - total) throw new InvalidDataException("Stock tool output bound exceeded.");
                total += n;
                if (data != null) data.Write(buffer, 0, n);
                if (hash != null) hash.AppendData(buffer, 0, n);
            }
            return new Output {
                Count=total, Data=data == null ? null : data.ToArray(),
                Sha=hash == null ? null : Convert.ToHexString(hash.GetHashAndReset()).ToLowerInvariant()
            };
        }
    }

    static async Task<Output> Run(string tool, string directory, string wixTemp, string[] argv, long cap, bool capture, bool hashing)
    {
        var input = new ProcessStartInfo {
            FileName=tool, WorkingDirectory=directory, UseShellExecute=false,
            CreateNoWindow=true, RedirectStandardInput=true,
            RedirectStandardOutput=true, RedirectStandardError=true
        };
        if (wixTemp != null) input.Environment["WIX_TEMP"]=wixTemp;
        foreach (string arg in argv) input.ArgumentList.Add(arg);
        using (var token = new CancellationTokenSource(TimeSpan.FromSeconds(120)))
        using (var child = new Process { StartInfo=input })
        {
            bool started=false;
            try {
                started=child.Start();
                if (!started) throw new IOException("Stock tool did not start.");
                child.StandardInput.Close();
                var output=ReadBounded(child.StandardOutput.BaseStream,cap,capture,hashing,token.Token);
                var error=ReadBounded(child.StandardError.BaseStream,16384,false,false,token.Token);
                var pending=new List<Task>{output,error,child.WaitForExitAsync(token.Token)};
                while (pending.Count != 0) {
                    Task completed=await Task.WhenAny(pending).WaitAsync(token.Token);
                    pending.Remove(completed);
                    await completed;
                }
                if (child.ExitCode != 0) throw new InvalidDataException("Stock tool refused.");
                return await output;
            } finally {
                token.Cancel();
                // Only this directly owned, fixed provider tool and its tree.
                // This is supervised I/O, not an OS confinement primitive.
                if (started && !child.HasExited) {
                    child.Kill(entireProcessTree:true);
                    if (!child.WaitForExit(2000)) throw new IOException("Stock child termination unconfirmed.");
                }
            }
        }
    }

    public static void Candle(string tool, string directory, string wixtemp)
    {
        Run(tool,directory,wixtemp,new[]{"-nologo","-wx","-arch","x64","-out","rehearsal.wixobj","rehearsal.wxs"},
            65536,false,false).GetAwaiter().GetResult();
    }
    public static void Light(string tool, string directory, string wixtemp)
    {
        Run(tool,directory,wixtemp,new[]{"-nologo","-wx","-sval","-out","CompileHome.msi","rehearsal.wixobj"},
            65536,false,false).GetAwaiter().GetResult();
    }
    public static string ListCab(string tool, string directory)
    {
        var output=Run(tool,directory,null,new[]{"l","-tcab","-slt","-ba","--","known-payload.cab"},
            4096,true,false).GetAwaiter().GetResult();
        return new UTF8Encoding(false,true).GetString(output.Data);
    }
    public static string HashCabMember(string tool, string directory, long expected)
    {
        if (expected < 90 || expected > 128L*1024*1024) throw new InvalidDataException("Unexpected payload size.");
        var output=Run(tool,directory,null,new[]{"e","-tcab","-so","-bd","--","known-payload.cab","NativeHomeExe"},
            expected,false,true).GetAwaiter().GetResult();
        if (output.Count != expected) throw new InvalidDataException("Unexpected payload length.");
        return output.Sha;
    }
    public static void VerifySingleCabHeader(string path, long exactSize)
    {
        if (exactSize < 36 || exactSize > 136L*1024*1024) throw new InvalidDataException("Invalid Cabinet size.");
        using (var file=new FileStream(path,FileMode.Open,FileAccess.Read,FileShare.Read))
        using (var bytes=new BinaryReader(file)) {
            uint signature=bytes.ReadUInt32();
            uint firstReserved=bytes.ReadUInt32();
            uint declaredBytes=bytes.ReadUInt32();
            uint secondReserved=bytes.ReadUInt32();
            uint fileTable=bytes.ReadUInt32();
            uint thirdReserved=bytes.ReadUInt32();
            byte minorVersion=bytes.ReadByte();
            byte majorVersion=bytes.ReadByte();
            ushort folders=bytes.ReadUInt16();
            ushort files=bytes.ReadUInt16();
            ushort flags=bytes.ReadUInt16();
            bytes.ReadUInt16(); // set ID is not an authority
            ushort disk=bytes.ReadUInt16();
            // No previous/next volumes and exactly the attached CAB bytes.
            if (signature != 0x4643534D || firstReserved != 0 || secondReserved != 0 || thirdReserved != 0 ||
                declaredBytes != exactSize || file.Length != exactSize || fileTable < 36 || fileTable >= declaredBytes ||
                minorVersion != 3 || majorVersion != 1 || folders != 1 || files != 1 ||
                (flags & ~4) != 0 || disk != 0)
                throw new InvalidDataException("Cabinet is not a single bounded payload.");
        }
    }
}
