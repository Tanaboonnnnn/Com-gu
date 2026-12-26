// Stock Windows x64 CI only. One cabinet from the just-built MSI, no path or file sink.
using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using Boundary = ComGuProductMsiReadback.ReadbackBoundary;

internal sealed class ComGuProductCabinet
{
    internal const int MaxBytes = 32 * 1024 * 1024;
    // Upstream x64 cloudflared is 39,072,256 bytes. Allow only its exact
    // fixed role up to a 40 MiB CAB (including cabinet framing).
    internal static int MaxBytesForKey(string key) =>
        key == "V5CloudflaredExe" ? 40 * 1024 * 1024 : MaxBytes;
    private const int MaxDecoderAlloc = 16 * 1024 * 1024;
    private const string InputName = "comgu-contained.cab";
    private static readonly IntPtr Failure = new IntPtr(-1);
    private static readonly IntPtr Sink = new IntPtr(2);

    private struct SourceSlot
    {
        internal IntPtr Handle;
        internal int Position;
    }

    internal sealed class MemberRefusal : IOException
    {
        internal Boundary Point { get; }

        internal MemberRefusal(Boundary point) : base("Bounded cabinet member verification refused.")
        {
            Point = point;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct FdiError { internal int Operation, Type, Error; }
    [StructLayout(LayoutKind.Sequential)]
    private struct Notification
    {
        internal int Bytes;
        internal IntPtr Name, Disk, Path, Context, Handle;
        internal ushort Date, Time, Attributes, Set, Cabinet, Folder;
        internal int Error;
    }

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate IntPtr Alloc(uint bytes);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate void Free(IntPtr data);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate IntPtr Open(IntPtr name, int flags, int mode);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate uint Read(IntPtr file, IntPtr data, uint bytes);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate uint Write(IntPtr file, IntPtr data, uint bytes);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int Close(IntPtr file);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int Seek(IntPtr file, int offset, int origin);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate IntPtr Notify(int type, IntPtr data);

    [DllImport("cabinet.dll", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern IntPtr FDICreate(Alloc alloc, Free free, Open open, Read read, Write write,
        Close close, Seek seek, int cpu, IntPtr error);
    [DllImport("cabinet.dll", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true,
        CharSet = CharSet.Ansi)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool FDICopy(IntPtr fdi, string name, string path, int flags, Notify notify,
        IntPtr decrypt, IntPtr context);
    [DllImport("cabinet.dll", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool FDIDestroy(IntPtr fdi);

    private readonly byte[] cabinet;
    private readonly string key;
    private readonly int expected;
    private readonly IncrementalHash digest;
    private readonly byte[] buffer = new byte[32768];
    private readonly Dictionary<IntPtr, int> allocations = new Dictionary<IntPtr, int>();
    private readonly SourceSlot[] sources = new SourceSlot[2];
    private int allocated, written, opens, inputs, members, enumerations;
    private long readBudget;
    private bool sinkOpen, closed;
    private Boundary? firstProblem;
    private bool Failed => firstProblem.HasValue;

    private ComGuProductCabinet(byte[] cabinet, string key, int expected, IncrementalHash digest)
    {
        this.cabinet = cabinet;
        this.key = key;
        this.expected = expected;
        this.digest = digest;
        readBudget = 4L * cabinet.Length + 32768;
    }

    internal static string Verify(byte[] cabinet, string key, int expected)
    {
        // Windows LLP64: long and BOOL are 32-bit; INT_PTR and pointers are 64-bit here.
        if (IntPtr.Size != 8 || Marshal.SizeOf<Notification>() != 64 || Marshal.SizeOf<FdiError>() != 12 ||
            (key != "V5DesktopExe" && key != "V5CuaDriverExe" && key != "V5TunnelClientExe" && key != "V5CloudflaredExe" && key != "V5CloudflaredManifest" && key != "V5ProviderNotices") ||
            expected < ((key == "V5CloudflaredManifest" || key == "V5ProviderNotices") ? 1 : 176) || expected > MaxBytesForKey(key))
            throw new MemberRefusal(Boundary.CabinetMemberInputs);
        CheckSinglePhysicalMember(cabinet, key, expected);
        using var digest = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        return new ComGuProductCabinet(cabinet, key, expected, digest).Run();
    }

    private static void CheckSinglePhysicalMember(byte[] a, string member, int expected)
    {
        uint U32(int at) => BinaryPrimitives.ReadUInt32LittleEndian(a.AsSpan(at, 4));
        ushort U16(int at) => BinaryPrimitives.ReadUInt16LittleEndian(a.AsSpan(at, 2));
        void Require(bool yes, Boundary point)
        {
            if (!yes) throw new MemberRefusal(point);
        }

        // Exact unsplit, unreserved, one-folder/one-file output from the scoped authoring.
        Require(a.Length >= 60 && a.Length <= MaxBytesForKey(member) && U32(0) == 0x4643534d && U32(4) == 0 &&
            U32(8) == a.Length && U32(12) == 0 && U32(16) == 44 && U32(20) == 0 &&
            a[24] == 3 && a[25] == 1 && U16(26) == 1 && U16(28) == 1 && U16(30) == 0 && U16(34) == 0,
            Boundary.CabinetPhysicalHeader);
        uint data = U32(36);
        int blocks = U16(40);
        int keyEnd = 60 + member.Length;
        Require(keyEnd < a.Length && data == keyEnd + 1 && blocks > 0 &&
            U32(44) == expected && U32(48) == 0 && U16(52) == 0 && a[keyEnd] == 0,
            Boundary.CabinetPhysicalMember);
        for (int i = 0; i < member.Length; i++)
            Require(a[60 + i] == member[i], Boundary.CabinetPhysicalMember);

        int at = (int)data, total = 0;
        for (int i = 0; i < blocks; i++)
        {
            Require(a.Length - at >= 8, Boundary.CabinetPhysicalData);
            int compressed = U16(at + 4), plain = U16(at + 6);
            Require(compressed > 0 && compressed <= a.Length - at - 8 &&
                plain > 0 && plain <= 32768 && plain <= expected - total, Boundary.CabinetPhysicalData);
            at += 8 + compressed;
            total += plain;
        }
        Require(at == a.Length && total == expected, Boundary.CabinetPhysicalData);
    }

    private string Run()
    {
        var alloc = new Alloc(Allocate);
        var free = new Free(Release);
        var open = new Open(OpenSource);
        var read = new Read(ReadSource);
        var write = new Write(WriteSink);
        var close = new Close(CloseLogical);
        var seek = new Seek(SeekSource);
        var notify = new Notify(Observe);
        IntPtr error = Marshal.AllocHGlobal(Marshal.SizeOf<FdiError>());
        IntPtr fdi = IntPtr.Zero;
        bool copied = false;
        try
        {
            Marshal.StructureToPtr(new FdiError(), error, false);
            // cpuUNKNOWN (-1); ERF remains in stable native storage through FDIDestroy.
            fdi = FDICreate(alloc, free, open, read, write, close, seek, -1, error);
            if (fdi == IntPtr.Zero)
                Mark(Boundary.CabinetFdiCreate);
            else if (!Failed)
            {
                copied = FDICopy(fdi, InputName, "", 0, notify, IntPtr.Zero, IntPtr.Zero);
                if (!copied) Mark(Boundary.CabinetFdiCopy);
            }
        }
        finally
        {
            try
            {
                if (fdi != IntPtr.Zero && !FDIDestroy(fdi)) Mark(Boundary.CabinetFdiDestroy);
                if (allocations.Count != 0) Mark(Boundary.CabinetFdiRelease);
            }
            finally
            {
                // No callback survives these synchronous APIs. A cleanup mismatch is never a proof.
                foreach (var ptr in allocations.Keys) Marshal.FreeHGlobal(ptr);
                Marshal.FreeHGlobal(error);
                GC.KeepAlive(alloc); GC.KeepAlive(free); GC.KeepAlive(open); GC.KeepAlive(read);
                GC.KeepAlive(write); GC.KeepAlive(close); GC.KeepAlive(seek); GC.KeepAlive(notify);
            }
        }
        if (!copied || Failed || sources[0].Handle != IntPtr.Zero || sources[1].Handle != IntPtr.Zero ||
            sinkOpen || inputs != 1 || members != 1 || !closed || written != expected)
            throw new MemberRefusal(firstProblem ?? Boundary.CabinetFdiCompletion);
        try
        {
            return Convert.ToHexString(digest.GetHashAndReset()).ToLowerInvariant();
        }
        catch
        {
            throw new MemberRefusal(Boundary.CabinetMemberHashFinalizing);
        }
    }

    // Keep the first refusal: a secondary native close/free after an abort does not replace it.
    private void Mark(Boundary point) => firstProblem ??= point;

    private T Deny<T>(Boundary point, T value)
    {
        Mark(point);
        return value;
    }

    private static bool IsAscii(IntPtr raw, string expected)
    {
        if (raw == IntPtr.Zero) return false;
        // FDI supplies null-terminated names; do not read beyond the first short mismatch.
        for (int i = 0; i <= expected.Length; i++)
        {
            int want = i == expected.Length ? 0 : expected[i];
            if (Marshal.ReadByte(raw, i) != want) return false;
        }
        return true;
    }

    private IntPtr Allocate(uint count)
    {
        IntPtr result = IntPtr.Zero;
        try
        {
            if (Failed || count == 0 || count > MaxDecoderAlloc - allocated || allocations.Count >= 64)
                return Deny(Boundary.CabinetFdiAllocate, IntPtr.Zero);
            result = Marshal.AllocHGlobal((int)count);
            allocations.Add(result, (int)count);
            allocated += (int)count;
            return result;
        }
        catch
        {
            if (result != IntPtr.Zero) Marshal.FreeHGlobal(result);
            return Deny(Boundary.CabinetFdiAllocate, IntPtr.Zero);
        }
    }

    private void Release(IntPtr data)
    {
        try
        {
            // The FDI free callback follows C free: a null input is a no-op.
            if (data == IntPtr.Zero) return;
            if (!allocations.Remove(data, out int size))
            {
                Mark(Boundary.CabinetFdiRelease);
                return;
            }
            allocated -= size;
            Marshal.FreeHGlobal(data);
        }
        catch { Mark(Boundary.CabinetFdiRelease); }
    }

    private int SourceIndex(IntPtr file)
    {
        if (file == IntPtr.Zero || file == Sink) return -1;
        for (int i = 0; i < sources.Length; i++)
        {
            if (sources[i].Handle == file) return i;
        }
        return -1;
    }

    private IntPtr OpenSource(IntPtr name, int flags, int ignoredMode)
    {
        try
        {
            // O_RDONLY=0, O_BINARY=0x8000, O_NOINHERIT=0x80; no external file even on refusal.
            if (Failed) return Failure;
            int slot = sources[0].Handle == IntPtr.Zero ? 0 : sources[1].Handle == IntPtr.Zero ? 1 : -1;
            if (slot < 0) return Deny(Boundary.CabinetFdiOpenActive, Failure);
            if (opens >= 4) return Deny(Boundary.CabinetFdiOpenBudget, Failure);
            int extra = flags & ~0x8080;
            if (extra != 0)
            {
                // UCRT _O_RANDOM and _O_SEQUENTIAL are cache hints. Classify, but still refuse.
                const int readHints = 0x0010 | 0x0020;
                Boundary point = (extra & ~readHints) == 0
                    ? Boundary.CabinetFdiOpenFlagsReadHintOnly
                    : Boundary.CabinetFdiOpenFlagsRefused;
                return Deny(point, Failure);
            }
            if (!IsAscii(name, InputName))
                return Deny(Boundary.CabinetFdiOpenName, Failure);
            // Only these four logical IDs can be issued; never reuse one during this decode.
            // Either slot reads the same immutable CAB, with its own cursor and the shared budget.
            IntPtr handle = new IntPtr(3 + opens);
            sources[slot] = new SourceSlot { Handle = handle };
            opens++;
            return handle;
        }
        catch { return Deny(Boundary.CabinetFdiOpenException, Failure); }
    }

    private uint ReadSource(IntPtr file, IntPtr data, uint count)
    {
        try
        {
            int slot = SourceIndex(file);
            if (Failed || slot < 0 || data == IntPtr.Zero || count > MaxBytesForKey(key))
                return Deny(Boundary.CabinetFdiRead, uint.MaxValue);
            ref SourceSlot source = ref sources[slot];
            int n = Math.Min((int)count, cabinet.Length - source.Position);
            if (n > readBudget) return Deny(Boundary.CabinetFdiRead, uint.MaxValue);
            if (n != 0) Marshal.Copy(cabinet, source.Position, data, n);
            source.Position += n;
            readBudget -= n;
            return (uint)n;
        }
        catch { return Deny(Boundary.CabinetFdiRead, uint.MaxValue); }
    }

    private uint WriteSink(IntPtr file, IntPtr data, uint count)
    {
        try
        {
            if (Failed || file != Sink || !sinkOpen || data == IntPtr.Zero || count > expected - written)
                return Deny(Boundary.CabinetFdiWrite, uint.MaxValue);
            for (int i = 0; i < (int)count;)
            {
                int n = Math.Min(buffer.Length, (int)count - i);
                Marshal.Copy(IntPtr.Add(data, i), buffer, 0, n);
                digest.AppendData(buffer, 0, n);
                i += n;
            }
            written += (int)count;
            return count;
        }
        catch { return Deny(Boundary.CabinetFdiWrite, uint.MaxValue); }
    }

    private int SeekSource(IntPtr file, int offset, int origin)
    {
        int slot = SourceIndex(file);
        if (Failed || slot < 0 || origin < 0 || origin > 2) return Deny(Boundary.CabinetFdiSeek, -1);
        ref SourceSlot source = ref sources[slot];
        long from = origin == 0 ? 0 : origin == 1 ? source.Position : cabinet.Length;
        long target = from + offset;
        if (target < 0 || target > cabinet.Length) return Deny(Boundary.CabinetFdiSeek, -1);
        source.Position = (int)target;
        return source.Position;
    }

    private int CloseLogical(IntPtr file)
    {
        int slot = SourceIndex(file);
        if (slot >= 0)
        {
            sources[slot] = default;
            return 0;
        }
        if (file == Sink && sinkOpen) sinkOpen = false;
        return Deny(Boundary.CabinetFdiClose, -1); // Only CLOSE_FILE_INFO marks the digest complete.
    }

    private IntPtr Observe(int type, IntPtr data)
    {
        try
        {
            if (Failed) return Failure;
            // Enumeration-status notifications carry no authority or consumed fields.
            if (type == 5)
                return ++enumerations <= 4 ? IntPtr.Zero : Deny(Boundary.CabinetFdiNotify, Failure);
            if (data == IntPtr.Zero) return Deny(Boundary.CabinetFdiNotify, Failure);
            Notification n = Marshal.PtrToStructure<Notification>(data);
            switch (type)
            {
                case 0: // CABINET_INFO
                    if (n.Cabinet != 0 || ++inputs != 1) return Deny(Boundary.CabinetFdiCabinetInfo, Failure);
                    return IntPtr.Zero;
                case 2: // COPY_FILE: return only the logical digest sink.
                    if (inputs != 1 || members != 0 || sinkOpen || n.Bytes != expected ||
                        !IsAscii(n.Name, key)) return Deny(Boundary.CabinetFdiMemberSelect, Failure);
                    members = 1;
                    sinkOpen = true;
                    return Sink;
                case 3: // CLOSE_FILE_INFO: refuse any execute indication.
                    if (members != 1 || !sinkOpen || closed || n.Handle != Sink || n.Bytes != 0 ||
                        written != expected || !IsAscii(n.Name, key))
                        return Deny(Boundary.CabinetFdiMemberClose, Failure);
                    sinkOpen = false;
                    closed = true;
                    return new IntPtr(1);
                default:
                    return Deny(Boundary.CabinetFdiNotify, Failure); // Partial, continuation, unknown.
            }
        }
        catch { return Deny(Boundary.CabinetFdiNotify, Failure); }
    }
}
