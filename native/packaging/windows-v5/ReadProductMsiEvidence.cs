// Product-only Windows stock CI data reader; cannot open an installation session.
#nullable enable
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

public static class ComGuProductMsiReadback
{
    private const int MaxMsi = 65 * 1024 * 1024;
    private const int TextLimit = 256;
    private const uint Done = 259;
    private const uint NoVersion = 1006;
    private const uint VariantString = 30; // VT_LPSTR even when consumed via the W API.
    private const uint VariantInteger = 3;
    private const string Msi = "msi.dll";
    private static readonly string[] Names = { "ComGu5Desktop.exe", "comgu-cua-driver.exe", "provider/tunnel-client.exe", "provider/cloudflared.exe", "provider/cloudflared-manifest.json", "provider/openai-provider-notices.txt" };
    private static readonly string[] Keys = { "V5DesktopExe", "V5CuaDriverExe", "V5TunnelClientExe", "V5CloudflaredExe", "V5CloudflaredManifest", "V5ProviderNotices" };
    private static readonly string[] Cabs = { "ComGu5Desktop.cab", "ComGu5CuaDriver.cab", "ComGu5TunnelClient.cab", "ComGu5Cloudflared.cab", "ComGu5CloudflaredManifest.cab", "ComGu5ProviderNotices.cab" };
    private const string IconName = "V5AppIcon.ico";
    private const int IconBytes = 131384;
    private const string IconSha = "2a791f66eb377226590d89df175420ef63e5b96e7cdd8caf45ab59692728f718";
    private const string SummaryStreamName = "\u0005SummaryInformation";
    private static readonly string[] Required = {
        "Component", "Directory", "Feature", "FeatureComponents", "File", "LaunchCondition",
        "Media", "Property", "Registry", "RemoveFile", "Upgrade", "Shortcut", "Icon",
        "Dialog", "Control", "ControlEvent", "EventMapping", "ListBox",
    };
    private static readonly string[] NonActionMetadata = {
        "ActionText", "Error", "MsiFileHash", "UIText", "_Validation",
    };

    // Source-derived from product default actions in WiX 3.14.1 Linker.SequenceActions
    // plus the File/Registry/RemoveFile cases and the same revision actions.xml.
    private static readonly (string Table, (string Name, int Order)[] Entries)[] Actions = {
        ("AdminExecuteSequence", new (string, int)[] {
            ("CostInitialize", 800),
            ("FileCost", 900),
            ("CostFinalize", 1000),
            ("InstallValidate", 1400),
            ("InstallInitialize", 1500),
            ("InstallAdminPackage", 3900),
            ("InstallFiles", 4000),
            ("InstallFinalize", 6600),
        }),
        ("AdminUISequence", new (string, int)[] {
            ("CostInitialize", 800),
            ("FileCost", 900),
            ("CostFinalize", 1000),
            ("ExecuteAction", 1300),
        }),
        ("AdvtExecuteSequence", new (string, int)[] {
            ("CostInitialize", 800),
            ("CostFinalize", 1000),
            ("InstallValidate", 1400),
            ("InstallInitialize", 1500),
            ("CreateShortcuts", 4500),
            ("PublishFeatures", 6300),
            ("PublishProduct", 6400),
            ("InstallFinalize", 6600),
        }),
        ("InstallExecuteSequence", new (string, int)[] {
            ("FindRelatedProducts", 25),
            ("LaunchConditions", 100),
            ("ValidateProductID", 700),
            ("CostInitialize", 800),
            ("FileCost", 900),
            ("CostFinalize", 1000),
            ("MigrateFeatureStates", 1200),
            ("InstallValidate", 1400),
            ("RemoveExistingProducts", 1401),
            ("InstallInitialize", 1500),
            ("ProcessComponents", 1600),
            ("UnpublishFeatures", 1800),
            ("RemoveRegistryValues", 2600),
            ("RemoveShortcuts", 3200),
            ("RemoveFiles", 3500),
            ("InstallFiles", 4000),
            ("CreateShortcuts", 4500),
            ("WriteRegistryValues", 5000),
            ("RegisterUser", 6000),
            ("RegisterProduct", 6100),
            ("PublishFeatures", 6300),
            ("PublishProduct", 6400),
            ("InstallFinalize", 6600),
        }),
        ("InstallUISequence", new (string, int)[] {
            ("FindRelatedProducts", 25),
            ("LaunchConditions", 100),
            ("ValidateProductID", 700),
            ("CostInitialize", 800),
            ("FileCost", 900),
            ("CostFinalize", 1000),
            ("MigrateFeatureStates", 1200),
            ("V5InstallDlg", 1250),
            ("V5ProgressDlg", 1280),
            ("ExecuteAction", 1300),
            ("V5FinishDlg", -1),
        }),
    };

    [StructLayout(LayoutKind.Sequential)]
    private struct FileHash { public uint Size, A, B, C, D; }

    [DllImport(Msi, CharSet = CharSet.Unicode, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiOpenDatabaseW(string path, IntPtr mode, out uint database);
    [DllImport(Msi, CharSet = CharSet.Unicode, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiDatabaseOpenViewW(uint database, string sql, out uint view);
    [DllImport(Msi, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiViewGetColumnInfo(uint view, uint how, out uint records);
    [DllImport(Msi, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiViewExecute(uint view, uint parameters);
    [DllImport(Msi, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiViewFetch(uint view, out uint record);
    [DllImport(Msi, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiRecordGetFieldCount(uint record);
    [DllImport(Msi, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool MsiRecordIsNull(uint record, uint field);
    [DllImport(Msi, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern int MsiRecordGetInteger(uint record, uint field);
    [DllImport(Msi, CharSet = CharSet.Unicode, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiRecordGetStringW(uint record, uint field, StringBuilder text, ref uint count);
    [DllImport(Msi, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiRecordReadStream(uint record, uint field, [Out] byte[]? data, ref uint count);
    [DllImport(Msi, CharSet = CharSet.Unicode, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiGetSummaryInformationW(uint database, string? file, uint update, out uint summary);
    [DllImport(Msi, CharSet = CharSet.Unicode, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiSummaryInfoGetPropertyW(uint summary, uint field, out uint variant,
        out int integer, out System.Runtime.InteropServices.ComTypes.FILETIME date, StringBuilder text, ref uint count);
    [DllImport(Msi, CharSet = CharSet.Unicode, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiGetFileVersionW(string path, StringBuilder version, ref uint versionCount,
        StringBuilder language, ref uint languageCount);
    [DllImport(Msi, CharSet = CharSet.Unicode, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiGetFileHashW(string path, uint options, ref FileHash hash);
    [DllImport(Msi, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint MsiCloseHandle(uint handle);

    private static void Require(bool condition, string phase)
    {
        if (!condition) throw new InvalidDataException("Product MSI readback refused: " + phase);
    }

    private sealed class Handle : IDisposable
    {
        internal uint Value { get; private set; }
        internal Handle(uint status, uint value, string phase)
        {
            Require(status == 0 && value != 0, phase);
            Value = value;
        }
        public void Dispose()
        {
            uint value = Value;
            Value = 0;
            if (value != 0) Require(MsiCloseHandle(value) == 0, "close MSI read handle");
        }
    }

    private static bool PlainText(string s) =>
        s.Length <= TextLimit && s.All(c => c >= ' ' && c <= '~');

    private static string Text(uint r, uint i)
    {
        Require(!MsiRecordIsNull(r, i), "unexpected text NULL");
        uint n = TextLimit + 1;
        var b = new StringBuilder((int)n);
        Require(MsiRecordGetStringW(r, i, b, ref n) == 0 && n == b.Length &&
            PlainText(b.ToString()), "bounded text");
        return b.ToString();
    }

    private static string CabinetStreamName(uint r)
    {
        Require(!MsiRecordIsNull(r, 1), "unexpected MSI stream name NULL");
        // _Streams.Name has a 62-character maximum; allow one exact property-set identity.
        const int maxNameChars = 62;
        uint capacity = maxNameChars + 1;
        var value = new StringBuilder((int)capacity);
        Require(MsiRecordGetStringW(r, 1, value, ref capacity) == 0 &&
            capacity == value.Length && capacity <= maxNameChars, "MSI stream name extent");
        string name = value.ToString();
        Require(Same(name, SummaryStreamName) || PlainText(name), "bounded MSI stream name");
        return name;
    }

    private static int Integer(uint r, uint i)
    {
        Require(!MsiRecordIsNull(r, i), "unexpected integer NULL");
        int n = MsiRecordGetInteger(r, i);
        Require(n != int.MinValue, "typed integer");
        return n;
    }

    private static byte[] Stream(uint r, uint i, int exactIconBytes = 0, int maxBytes = ComGuProductCabinet.MaxBytes)
    {
        uint n = 0;
        Require(!MsiRecordIsNull(r, i) && MsiRecordReadStream(r, i, null, ref n) == 0 &&
            (exactIconBytes != 0 ? n == exactIconBytes : n >= 60 && n <= maxBytes),
            "bounded binary stream extent");
        var bytes = new byte[(int)n];
        uint actual = n;
        Require(MsiRecordReadStream(r, i, bytes, ref actual) == 0 && actual == n, "complete CAB stream");
        byte[] extra = new byte[1];
        uint tail = 1;
        Require(MsiRecordReadStream(r, i, extra, ref tail) == 0 && tail == 0, "CAB stream end");
        return bytes;
    }

    private static string CheckedIcon(uint record)
    {
        byte[] icon = Stream(record, 2, IconBytes);
        string hash = Convert.ToHexString(SHA256.HashData(icon)).ToLowerInvariant();
        Require(Same(hash, IconSha), "exact checked-in ComGu icon");
        return hash;
    }

    private static string Quoted(string s) => "`" + s + "`";

    // Only C# literals and the immutable Actions array supply SQL identifiers.
    // s/S = text, i/I = integer, b = binary. Uppercase permits an actual SQL NULL.
    private static void Rows(uint db, string table, int cap, string layout, Action<uint> visit,
        params string[] cols) =>
        ReadRows(db, table, cap, layout, visit, null, cols);

    private static void ReadRows(uint db, string table, int cap, string layout, Action<uint> visit,
        Trace? inventory, params string[] cols)
    {
        inventory?.Enter(ReadbackBoundary.CabinetInventorySchema);
        Require(cols.Length == layout.Length, "internal row schema");
        string sql = "SELECT " + string.Join(", ", cols.Select(Quoted)) + " FROM " + Quoted(table);
        uint status = MsiDatabaseOpenViewW(db, sql, out uint view);
        using var v = new Handle(status, view, "open fixed view");
        status = MsiViewGetColumnInfo(v.Value, 0, out uint names);
        using var columnNames = new Handle(status, names, "column names");
        status = MsiViewGetColumnInfo(v.Value, 1, out uint types);
        using var columnTypes = new Handle(status, types, "column types");
        Require(MsiRecordGetFieldCount(columnNames.Value) == cols.Length &&
            MsiRecordGetFieldCount(columnTypes.Value) == cols.Length, "view field count");
        for (int j = 0; j < cols.Length; j++)
        {
            var i = (uint)j + 1;
            Require(Text(columnNames.Value, i) == cols[j], "view field name");
            string def = Text(columnTypes.Value, i);
            Require(def.Length >= 2 && def.Length <= 4 && def.Skip(1).All(c => c >= '0' && c <= '9'),
                "view field definition");
            char got = char.ToLowerInvariant(def[0]);
            char want = char.ToLowerInvariant(layout[j]);
            Require(want == 's' ? (got == 's' || got == 'l') :
                want == 'i' ? got == 'i' && (def[1..] == "2" || def[1..] == "4") :
                want == 'b' && got == 'v' && def[1..] == "0", "view field type");
        }
        Require(MsiViewExecute(v.Value, 0) == 0, "read fixed view");
        for (int seen = 0; ; seen++)
        {
            inventory?.Enter(ReadbackBoundary.CabinetInventoryFetch);
            status = MsiViewFetch(v.Value, out uint row);
            if (status == Done)
            {
                Require(row == 0, "end-of-view handle");
                break;
            }
            using var r = new Handle(status, row, "fetch record");
            inventory?.Enter(ReadbackBoundary.CabinetInventoryExtent);
            Require(seen < cap && MsiRecordGetFieldCount(r.Value) == cols.Length, "row extent");
            inventory?.Enter(ReadbackBoundary.CabinetInventoryNull);
            for (int j = 0; j < cols.Length; j++)
                Require(char.IsUpper(layout[j]) || !MsiRecordIsNull(r.Value, (uint)j + 1), "row NULL");
            visit(r.Value);
        }
    }

    private static object?[][] Data(uint db, string table, int max, string layout, params string[] cols)
    {
        var output = new List<object?[]>(max);
        Rows(db, table, max, layout, r =>
        {
            var row = new object?[cols.Length];
            for (int j = 0; j < cols.Length; j++)
            {
                uint i = (uint)j + 1;
                if (!MsiRecordIsNull(r, i))
                {
                    if (char.ToLowerInvariant(layout[j]) == 'i') row[j] = Integer(r, i);
                    else row[j] = Text(r, i);
                }
            }
            output.Add(row);
        }, cols);
        return output.ToArray();
    }

    private static object?[][] TakeColumns(object?[][] rows, int count) =>
        rows.Select(row => row.Take(count).ToArray()).ToArray();

    private static object[] Summary(uint db)
    {
        uint status = MsiGetSummaryInformationW(db, null, 0, out uint info);
        using var sum = new Handle(status, info, "open read-only summary");
        uint size = 257;
        var text = new StringBuilder((int)size);
        Require(MsiSummaryInfoGetPropertyW(sum.Value, 7, out uint type, out _, out _, text, ref size) == 0 &&
            type == VariantString && text.ToString() == "x64;1033", "summary template");
        int ReadNumber(uint property)
        {
            // Windows Installer still requires a non-null caller buffer for its string output slot.
            var unusedText = new StringBuilder(1);
            uint capacity = (uint)unusedText.Capacity;
            Require(MsiSummaryInfoGetPropertyW(sum.Value, property, out uint kind, out int value,
                out _, unusedText, ref capacity) == 0 && kind == VariantInteger, "summary numeric type");
            return value;
        }
        int version = ReadNumber(14);
        int flags = ReadNumber(15);
        Require(version == 500 && flags == 10, "summary engine/scope");
        return new object[] { text.ToString(), flags };
    }

    private static void CheckActions(uint db)
    {
        foreach (var scope in Actions)
        {
            var want = new Dictionary<string, int>(StringComparer.Ordinal);
            foreach (var action in scope.Entries) want.Add(action.Name, action.Order);
            Rows(db, scope.Table, want.Count, "sSi", r =>
            {
                string name = Text(r, 1);
                bool authoredUi = scope.Table == "InstallUISequence" &&
                    (name == "V5InstallDlg" || name == "V5ProgressDlg" || name == "V5FinishDlg");
                Require((authoredUi ? !MsiRecordIsNull(r, 2) && Text(r, 2) == "NOT Installed"
                        : MsiRecordIsNull(r, 2)) &&
                    want.Remove(name, out int order) && Integer(r, 3) == order,
                    "closed standard action or exact authored UI action/condition");
            }, "Action", "Condition", "Sequence");
            Require(want.Count == 0, "missing standard action");
        }
    }

    private static string HashHeld(FileStream stream, long length)
    {
        long before = stream.Position;
        try
        {
            Require(length > 0 && length <= MaxMsi && stream.Length == length, "held digest extent");
            stream.Position = 0;
            using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            var buffer = new byte[32768];
            for (long remaining = length; remaining > 0;)
            {
                int n = stream.Read(buffer, 0, (int)Math.Min(remaining, buffer.Length));
                Require(n > 0 && n <= remaining, "held digest read");
                hash.AppendData(buffer, 0, n);
                remaining -= n;
            }
            Require(stream.ReadByte() < 0 && stream.Length == length, "held digest EOF");
            return Convert.ToHexString(hash.GetHashAndReset()).ToLowerInvariant();
        }
        finally { stream.Position = before; }
    }

    private static (string? Version, string? Language, int[]? Hash) FileMetadata(FileStream held)
    {
        uint vc = 257, lc = 257;
        var v = new StringBuilder((int)vc);
        var l = new StringBuilder((int)lc);
        // These APIs read the same retained role path; the job owns the namespace and no write/delete share.
        uint status = MsiGetFileVersionW(held.Name, v, ref vc, l, ref lc);
        if (status == 0 && v.Length != 0)
        {
            Require(PlainText(v.ToString()) && PlainText(l.ToString()) &&
                Regex.IsMatch(v.ToString(), @"\A[0-9]+(?:\.[0-9]+){3}\z", RegexOptions.CultureInvariant),
                "version resource text");
            return (v.ToString(), l.Length == 0 ? null : l.ToString(), null);
        }
        Require(status == NoVersion || (status == 0 && v.Length == 0 && l.Length == 0), "version resource read");
        var hash = new FileHash { Size = (uint)Marshal.SizeOf<FileHash>() };
        Require(MsiGetFileHashW(held.Name, 0, ref hash) == 0, "unversioned file metadata");
        // WiX Binder's MSI metadata; not the product SHA-256 check.
        return (null, null, new[] { unchecked((int)hash.A), unchecked((int)hash.B),
            unchecked((int)hash.C), unchecked((int)hash.D) });
    }

    private static bool Same(string? a, string? b) => string.Equals(a, b, StringComparison.Ordinal);

    private static void RequireLiveInput(FileStream value, long maximum)
    {
        Require(value.CanRead && !value.CanWrite && value.CanSeek && !value.SafeFileHandle.IsInvalid &&
            !value.SafeFileHandle.IsClosed && value.Length > 0 && value.Length <= maximum, "held input");
    }

    // Only called by the separately reviewed stock co-builder after New-ComGu5ProductPayloadStage.
    // The caller must own the fresh scratch tree, open the exact fresh MSI with FileShare.Read,
    // and keep Stage V2's original holds through this call and the JS projection. No path/workspace API.
    public enum ReadbackBoundary
    {
        HeldInputs, HeldMsiDigest, OpenDatabase, Summary, TableInventory, SubstorageInventory,
        StandardActions, AuthoredRows, FileMetadata, CabinetInventory, CabinetInventorySchema,
        CabinetInventoryFetch, CabinetInventoryExtent, CabinetInventoryNull, CabinetInventoryName,
        CabinetInventoryDuplicate, CabinetInventoryUnexpected, CabinetInventoryMissing, CabinetStreamBytes,
        CabinetMember, CabinetMemberInputs, CabinetPhysicalHeader, CabinetPhysicalMember, CabinetPhysicalData,
        CabinetFdiCreate, CabinetFdiAllocate, CabinetFdiRelease,
        CabinetFdiOpenActive, CabinetFdiOpenBudget, CabinetFdiOpenFlagsReadHintOnly,
        CabinetFdiOpenFlagsRefused, CabinetFdiOpenName, CabinetFdiOpenException, CabinetFdiRead,
        CabinetFdiWrite, CabinetFdiSeek, CabinetFdiClose, CabinetFdiNotify, CabinetFdiCabinetInfo,
        CabinetFdiMemberSelect, CabinetFdiMemberClose, CabinetFdiCopy, CabinetFdiDestroy, CabinetFdiCompletion,
        CabinetMemberHashFinalizing, CabinetDigest, HeldMsiRecheck, CloseDatabase,
    }

    public sealed class ReadbackRefusal : IOException
    {
        public ReadbackBoundary Boundary { get; }
        public int VerifiedCabinetRoles { get; }
        public bool SawSummaryStreamMetadata { get; }
        public string TableInventoryDetail { get; }

        internal ReadbackRefusal(ReadbackBoundary boundary, int verifiedCabinetRoles, bool sawSummaryStreamMetadata,
            string tableInventoryDetail)
            : base("Product MSI typed readback did not complete.")
        {
            Boundary = boundary;
            VerifiedCabinetRoles = verifiedCabinetRoles;
            SawSummaryStreamMetadata = sawSummaryStreamMetadata;
            TableInventoryDetail = tableInventoryDetail;
        }
    }

    private sealed class Trace
    {
        internal ReadbackBoundary Boundary = ReadbackBoundary.HeldInputs;
        internal int VerifiedCabinetRoles;
        internal bool SawSummaryStreamMetadata;
        internal string TableInventoryDetail = "unavailable";

        internal void Enter(ReadbackBoundary boundary) => Boundary = boundary;
    }

    public static Dictionary<string, object> Collect(FileStream database, FileStream[] holds,
        object[][] payloads, string productCode, string version)
    {
        var trace = new Trace();
        try
        {
            return CollectObserved(database, holds, payloads, productCode, version, trace);
        }
        catch
        {
            // Fixed boundary, bounded progress, and one sanitized table identifier only.
            // Never native errors, paths, or ordinary row contents.
            throw new ReadbackRefusal(trace.Boundary, trace.VerifiedCabinetRoles, trace.SawSummaryStreamMetadata,
                trace.TableInventoryDetail);
        }
    }

    private static Dictionary<string, object> CollectObserved(FileStream database, FileStream[] holds,
        object[][] payloads, string productCode, string version, Trace trace)
    {
        Require(OperatingSystem.IsWindows() && RuntimeInformation.ProcessArchitecture == Architecture.X64 &&
            Environment.GetEnvironmentVariable("RUNNER_ENVIRONMENT") == "github-hosted" &&
            Environment.GetEnvironmentVariable("GITHUB_REPOSITORY") == "Tanaboonnnnn/Com-gu" &&
            Environment.GetEnvironmentVariable("GITHUB_REF") == "refs/heads/rewrite/v5-native" &&
            Environment.GetEnvironmentVariable("GITHUB_EVENT_NAME") == "workflow_dispatch" &&
            Environment.GetEnvironmentVariable("GITHUB_RUN_ATTEMPT") == "1" &&
            Environment.GetEnvironmentVariable("GITHUB_JOB") == "v5-windows-core-link-only" &&
            Environment.GetEnvironmentVariable("RUNNER_OS") == "Windows" &&
            Environment.GetEnvironmentVariable("RUNNER_ARCH") == "X64" &&
            Environment.GetEnvironmentVariable("ImageVersion") == "20261213.340.1",
            "stock caller scope");
        RequireLiveInput(database, MaxMsi);
        Require(holds.Length == Names.Length && payloads.Length == Names.Length && productCode.Length == 38 &&
            version.Length <= 11 && PlainText(productCode) && PlainText(version), "bounded payload/identity");
        string? work = Path.GetDirectoryName(database.Name);
        string? scratch = work == null ? null : Path.GetDirectoryName(work);
        Require(scratch != null && Path.GetFileName(work) == "msi-work" &&
            Path.GetFileName(database.Name) == "ComGu5.msi", "fixed owned package path");
        string? refSha = Environment.GetEnvironmentVariable("GITHUB_SHA");
        Require(refSha != null && Regex.IsMatch(refSha, @"\A[0-9a-f]{40}\z", RegexOptions.CultureInvariant) &&
            Same(refSha, Environment.GetEnvironmentVariable("GITHUB_WORKFLOW_SHA")) &&
            Same("product-msi:" + refSha, Environment.GetEnvironmentVariable("COMGU_WINDOWS_PRODUCT_MSI_SELECTOR")),
            "immutable reviewed product selector");
        string? runnerTemp = Environment.GetEnvironmentVariable("RUNNER_TEMP");
        string? run = Environment.GetEnvironmentVariable("GITHUB_RUN_ID");
        Require(runnerTemp != null && run != null &&
            Regex.IsMatch(run, @"\A[1-9][0-9]{0,19}\z", RegexOptions.CultureInvariant) &&
            Same(Path.GetDirectoryName(scratch), runnerTemp), "job-owned scratch parent");
        string leaf = Path.GetFileName(scratch!) ?? "";
        string prefix = "comgu-v5-product-" + run + "-a1-";
        Require(leaf.StartsWith(prefix, StringComparison.Ordinal) &&
            Regex.IsMatch(leaf[prefix.Length..], @"\A[0-9a-f]{32}\z", RegexOptions.CultureInvariant),
            "job-owned scratch leaf");
        var expected = new object[Names.Length][];
        var sha = new string[Names.Length];
        var size = new int[Names.Length];
        for (int i = 0; i < Names.Length; i++)
        {
            RequireLiveInput(holds[i], ComGuProductCabinet.MaxBytesForKey(Keys[i]));
            object[] row = payloads[i];
            Require(row.Length == 5 && Equals(row[0], Names[i]) && row[1] is long bytes &&
                bytes == holds[i].Length && bytes >= (i < 4 ? 176 : 1) && row[2] is string hash &&
                hash.Length == 64 && Regex.IsMatch(hash, @"\A[0-9a-f]{64}\z", RegexOptions.CultureInvariant) &&
                Equals(row[3], i < 4 ? "amd64" : "none") && Equals(row[4], i < 4 ? "pe32+" : "data") &&
                Same(holds[i].Name, Path.Combine(scratch!, "msi-input", Names[i].Replace('/', Path.DirectorySeparatorChar))), "fixed held staged role");
            size[i] = checked((int)(long)row[1]);
            sha[i] = (string)row[2];
            Require(Same(HashHeld(holds[i], size[i]), sha[i]), "held staged SHA-256");
            expected[i] = new object[] { Names[i], size[i], sha[i], row[3], row[4] };
        }
        trace.Boundary = ReadbackBoundary.HeldMsiDigest;
        long msiBytes = database.Length;
        string msiSha = HashHeld(database, msiBytes);

        trace.Boundary = ReadbackBoundary.OpenDatabase;
        uint status = MsiOpenDatabaseW(database.Name, IntPtr.Zero, out uint raw);
        using var db = new Handle(status, raw, "open MSIDBOPEN_READONLY");
        uint d = db.Value;
        trace.Boundary = ReadbackBoundary.Summary;
        object[] summary = Summary(d);
        trace.Boundary = ReadbackBoundary.TableInventory;
        HashSet<string> allowed = new HashSet<string>(Required, StringComparer.Ordinal);
        allowed.UnionWith(NonActionMetadata);
        allowed.UnionWith(Actions.Select(x => x.Table));
        var tables = new HashSet<string>(StringComparer.Ordinal);
        // Read at most one extra table so its bounded identifier can distinguish
        // an unexpected table from missing authoring. Membership remains closed.
        Rows(d, "_Tables", allowed.Count + 1, "s", r =>
        {
            string name = Text(r, 1);
            if (!allowed.Contains(name))
            {
                trace.TableInventoryDetail = Regex.IsMatch(name, @"\A[A-Za-z_][A-Za-z0-9_]{0,31}\z",
                    RegexOptions.CultureInvariant) ? "unexpected:" + name : "unexpected_invalid_identifier";
                Require(false, "ordinary table set");
            }
            if (!tables.Add(name))
            {
                trace.TableInventoryDetail = "duplicate:" + name;
                Require(false, "ordinary table set");
            }
        }, "Name");
        string? missing = Required.Concat(Actions.Select(x => x.Table)).FirstOrDefault(name => !tables.Contains(name));
        if (missing != null)
        {
            trace.TableInventoryDetail = "missing:" + missing;
            Require(false, "required tables");
        }
        trace.Boundary = ReadbackBoundary.SubstorageInventory;
        Rows(d, "_Storages", 0, "s", _ => throw new InvalidDataException("Unexpected MSI substorage."), "Name");
        trace.Boundary = ReadbackBoundary.StandardActions;
        CheckActions(d);

        trace.Boundary = ReadbackBoundary.AuthoredRows;
        var observed = new Dictionary<string, object>(StringComparer.Ordinal)
        {
            ["summary"] = summary,
            ["tables"] = tables.OrderBy(s => s, StringComparer.Ordinal).ToArray(),
            ["properties"] = Data(d, "Property", 8, "ss", "Property", "Value"),
            ["upgrade"] = Data(d, "Upgrade", 2, "sSSSiSs",
                "UpgradeCode", "VersionMin", "VersionMax", "Language", "Attributes", "Remove", "ActionProperty"),
            ["launchConditions"] = Data(d, "LaunchCondition", 1, "ss", "Condition", "Description"),
            ["directories"] = Data(d, "Directory", 5, "sSs", "Directory", "Directory_Parent", "DefaultDir"),
            ["featureComponents"] = Data(d, "FeatureComponents", Names.Length + 1, "ss", "Feature_", "Component_"),
            ["registry"] = Data(d, "Registry", Names.Length + 1, "sissss",
                "Registry", "Root", "Key", "Name", "Value", "Component_"),
            ["shortcuts"] = Data(d, "Shortcut", 1, "sssssSSISIISSISI",
                "Shortcut", "Directory_", "Name", "Component_", "Target", "Arguments", "Description",
                "Hotkey", "Icon_", "IconIndex", "ShowCmd", "WkDir", "DisplayResourceDLL",
                "DisplayResourceId", "DescriptionResourceDLL", "DescriptionResourceId"),
            ["dialogs"] = Data(d, "Dialog", 4, "siiiiissSS",
                "Dialog", "HCentering", "VCentering", "Width", "Height", "Attributes", "Title",
                "Control_First", "Control_Default", "Control_Cancel"),
            ["controls"] = Data(d, "Control", 11, "sssiiiiiSSSS",
                "Dialog_", "Control", "Type", "X", "Y", "Width", "Height", "Attributes",
                "Property", "Text", "Control_Next", "Help"),
            ["controlEvents"] = Data(d, "ControlEvent", 6, "sssssi",
                "Dialog_", "Control_", "Event", "Argument", "Condition", "Ordering"),
            ["eventMappings"] = Data(d, "EventMapping", 1, "ssss",
                "Dialog_", "Control_", "Event", "Attribute"),
            // WiX 3.14.1 Linker.cs handles every Dialog by ensuring ListBox.
            // Our authored UI uses no list boxes: require the exact empty typed table.
            ["listBoxes"] = Data(d, "ListBox", 0, "sisS",
                "Property", "Order", "Value", "Text"),
            ["removeFiles"] = Data(d, "RemoveFile", 2, "ssSsi",
                "FileKey", "Component_", "FileName", "DirProperty", "InstallMode"),
        };
        var icons = new List<object[]>(1);
        Rows(d, "Icon", 1, "sb", r =>
        {
            Require(Text(r, 1) == IconName, "exact ARP icon name");
            icons.Add(new object[] { IconName, IconBytes, CheckedIcon(r) });
        }, "Name", "Data");
        Require(icons.Count == 1, "missing ARP icon");
        observed["icons"] = icons.ToArray();
        var dirs = (object?[][])observed["directories"];
        foreach (var row in dirs) if (Equals(row[0], "TARGETDIR") && row[1] == null) row[1] = "";

        var feature = Data(d, "Feature", 1, "sSiiSSIS",
            "Feature", "Feature_Parent", "Level", "Attributes", "Title", "Description", "Display", "Directory_");
        Require(feature.Length == 1 && Equals(feature[0][4], "ComGu 5") && feature[0][5] == null &&
            Equals(feature[0][6], 2) && feature[0][7] == null, "extra feature semantics");
        if (feature[0][1] == null) feature[0][1] = "";
        observed["features"] = TakeColumns(feature, 4);

        var components = Data(d, "Component", Names.Length + 1, "sssisS",
            "Component", "ComponentId", "Directory_", "Attributes", "KeyPath", "Condition");
        // KeyPath is the fixed HKCU value (secondary exact comparison by projection).
        Require(components.Length == Names.Length + 1 && components.All(r => r[5] == null), "component condition");
        observed["components"] = TakeColumns(components, 5);

        var media = Data(d, "Media", Names.Length, "iisSSS",
            "DiskId", "LastSequence", "Cabinet", "Source", "DiskPrompt", "VolumeLabel");
        Require(media.Length == Names.Length && media.All(r => r[3] == null && r[4] == null && r[5] == null),
            "media source/label");
        observed["media"] = TakeColumns(media, 3);

        trace.Boundary = ReadbackBoundary.FileMetadata;
        var files = Data(d, "File", Names.Length, "sssiiiSS",
            "File", "Component_", "FileName", "FileSize", "Attributes", "Sequence", "Version", "Language");
        Require(files.Length == Names.Length, "exact file rows");
        var hashes = new Dictionary<string, int[]>(StringComparer.Ordinal);
        for (int i = 0; i < Names.Length; i++)
        {
            object?[][] role = files.Where(r => Equals(r[0], Keys[i])).ToArray();
            Require(role.Length == 1 && Equals(role[0][3], size[i]), "exact file key and length");
            var witness = FileMetadata(holds[i]);
            Require(Equals(role[0][6], witness.Version) && Equals(role[0][7], witness.Language),
                "no substituted version, language, or companion");
            if (witness.Hash != null) hashes.Add(Keys[i], witness.Hash);
        }
        Require(tables.Contains("MsiFileHash") == (hashes.Count != 0), "unversioned hash table set");
        if (hashes.Count != 0)
        {
            Rows(d, "MsiFileHash", hashes.Count, "siiiii", r =>
            {
                Require(hashes.Remove(Text(r, 1), out int[]? found) && found != null &&
                    Integer(r, 2) == 0 && Enumerable.Range(0, 4).All(i => found[i] == Integer(r, (uint)i + 3)),
                    "unversioned MSI hash rows");
            }, "File_", "Options", "HashPart1", "HashPart2", "HashPart3", "HashPart4");
            Require(hashes.Count == 0, "missing unversioned hash row");
        }
        observed["files"] = TakeColumns(files, 6);

        trace.Boundary = ReadbackBoundary.CabinetInventory;
        var members = new List<object[]>(Names.Length);
        var remaining = new HashSet<string>(Cabs, StringComparer.Ordinal);
        bool sawIconStream = false;
        ReadRows(d, "_Streams", Names.Length + 2, "sb", r =>
        {
            trace.Boundary = ReadbackBoundary.CabinetInventoryName;
            string name = CabinetStreamName(r);
            if (Same(name, SummaryStreamName))
            {
                // Summary() already verified the MSI properties. This is inventory only, never a CAB.
                trace.Boundary = ReadbackBoundary.CabinetInventoryDuplicate;
                Require(!trace.SawSummaryStreamMetadata, "duplicate standard summary stream");
                trace.SawSummaryStreamMetadata = true;
                return;
            }
            if (Same(name, "Icon." + IconName))
            {
                Require(!sawIconStream, "duplicate icon stream");
                sawIconStream = true;
                _ = CheckedIcon(r);
                return;
            }
            trace.Boundary = ReadbackBoundary.CabinetInventoryUnexpected;
            int i = Array.FindIndex(Cabs, expectedName => Same(name, expectedName));
            Require(i >= 0, "unexpected embedded stream");
            trace.Boundary = ReadbackBoundary.CabinetInventoryDuplicate;
            Require(remaining.Remove(name), "duplicate cabinet stream");
            trace.Boundary = ReadbackBoundary.CabinetStreamBytes;
            byte[] contained = Stream(r, 2, maxBytes: ComGuProductCabinet.MaxBytesForKey(Keys[i]));
            trace.Boundary = ReadbackBoundary.CabinetMember;
            string hash;
            try
            {
                hash = ComGuProductCabinet.Verify(contained, Keys[i], size[i]);
            }
            catch (ComGuProductCabinet.MemberRefusal refusal)
            {
                trace.Boundary = refusal.Point;
                throw;
            }
            trace.Boundary = ReadbackBoundary.CabinetDigest;
            Require(Same(hash, sha[i]), "cabinet member vs held staged bytes");
            members.Add(new object[] { name, Keys[i], size[i], hash });
            trace.VerifiedCabinetRoles = members.Count;
        }, trace, "Name", "Data");
        trace.Boundary = ReadbackBoundary.CabinetInventoryMissing;
        Require(remaining.Count == 0, "missing cabinet");
        observed["members"] = members.ToArray();
        trace.Boundary = ReadbackBoundary.HeldMsiRecheck;
        Require(Same(HashHeld(database, msiBytes), msiSha), "recheck held MSI");

        // This is a detached observation. The caller must run the existing WXS projection before
        // reporting it. No install, UAC, default ICE, process pairing, or useful release is observed.
        trace.Boundary = ReadbackBoundary.CloseDatabase;
        return new Dictionary<string, object>(StringComparer.Ordinal)
        {
            ["build"] = new Dictionary<string, object>(StringComparer.Ordinal) {
                ["productCode"] = productCode, ["version"] = version, ["payloads"] = expected,
            },
            ["observed"] = observed,
            ["msi"] = new Dictionary<string, object>(StringComparer.Ordinal) {
                ["bytes"] = msiBytes, ["sha256"] = msiSha,
            },
        };
    }
}
