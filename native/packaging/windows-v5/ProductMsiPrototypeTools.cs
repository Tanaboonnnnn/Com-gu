// Optional stock GitHub product proof. Only known build tools; never a ComGu executable or MSI session.
#nullable enable
using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;

public static class ComGuProductMsiPrototypeTools
{
    private static readonly UTF8Encoding Utf8 = new UTF8Encoding(false, true);

    private static async Task<byte[]> Capture(Stream stream, int limit, bool keep, CancellationToken cancel)
    {
        var buffer = new byte[8192];
        using var held = new MemoryStream();
        int total = 0;
        while (true)
        {
            int n = await stream.ReadAsync(buffer.AsMemory(0, Math.Min(buffer.Length, limit - total + 1)), cancel);
            if (n == 0) return keep ? held.ToArray() : Array.Empty<byte>();
            total += n;
            if (total > limit) throw new InvalidDataException("A fixed build process output exceeded its bound.");
            if (keep) held.Write(buffer, 0, n);
        }
    }

    private static async Task Send(StreamWriter writer, string? message, CancellationToken cancel)
    {
        try
        {
            if (message != null)
            {
                if (Utf8.GetByteCount(message) > 16384) throw new InvalidDataException("Bounded projection input required.");
                await writer.WriteAsync(message.AsMemory(), cancel);
                await writer.FlushAsync(cancel);
            }
        }
        finally { writer.Close(); }
    }

    private static async Task<string> Run(string tool, string work, string[] arguments, string? input,
        string? wixTemp, int stdoutCap, int stderrCap, bool keep, TimeSpan timeout)
    {
        var start = new ProcessStartInfo
        {
            FileName = tool,
            WorkingDirectory = work,
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            StandardInputEncoding = Utf8,
        };
        // The trusted product coordinator already refuses inherited standalone selector keys.
        // Keep them absent in each isolated child; never substitute a bare/home operator selector.
        start.Environment.Remove("COMGU_CORE_LINK_SHA");
        start.Environment.Remove("COMGU_PRODUCT_DESKTOP_LINK_SHA");
        if (wixTemp != null) start.Environment["WIX_TEMP"] = wixTemp;
        foreach (var arg in arguments) start.ArgumentList.Add(arg);
        using var cancel = new CancellationTokenSource(timeout);
        using var child = new Process { StartInfo = start };
        bool started = false;
        try
        {
            started = child.Start();
            if (!started) throw new InvalidDataException("The fixed build child could not start.");
            var output = Capture(child.StandardOutput.BaseStream, stdoutCap, keep, cancel.Token);
            var error = Capture(child.StandardError.BaseStream, stderrCap, false, cancel.Token);
            var inputDone = Send(child.StandardInput, input, cancel.Token);
            var exited = child.WaitForExitAsync(cancel.Token);
            Task[] pending = { output, error, inputDone, exited };
            while (pending.Length != 0)
            {
                var complete = await Task.WhenAny(pending).WaitAsync(cancel.Token);
                await complete;
                pending = pending.Where(task => task != complete).ToArray();
            }
            if (child.ExitCode != 0) throw new InvalidDataException("The fixed build child refused the source.");
            return Utf8.GetString(await output);
        }
        finally
        {
            cancel.Cancel();
            // Request termination only for the exact child this invocation started.
            // Observe its exit for a limited interval; descendants and cleanup are unverified.
            if (started && !child.HasExited)
            {
                child.Kill(entireProcessTree: false);
                if (!child.WaitForExit(2000))
                    throw new InvalidDataException("The directly started build child exit was not verified.");
            }
        }
    }

    // The trusted co-builder verifies full exact paths, stable reads and source hashes before these calls.
    public static string[] LinkRole(string pwsh, string work, string helper, string nonce, string role)
    {
        if (role != "desktop")
            throw new InvalidDataException("Unexpected product role.");
        string[] labels = { "PRODUCT_DESKTOP_ROLE", "PRODUCT_CUA_DRIVER_ROLE" };
        const string leaf = "windows-product-desktop-link-only.ps1";
        if (!string.Equals(Path.GetFileName(helper), leaf, StringComparison.Ordinal) ||
            !Regex.IsMatch(nonce, @"\A[a-f0-9]{32}\z", RegexOptions.CultureInvariant))
            throw new InvalidDataException("A fixed isolated product role is required.");
        string output = Run(pwsh, work, new[] {
            "-NoLogo", "-NoProfile", "-NonInteractive", "-File", helper, "-PairedProductNonce", nonce,
        }, null, null, 1048576, 1048576, true, TimeSpan.FromMinutes(18))
            .GetAwaiter().GetResult();
        string[] rows = output.Split('\n').Select(row => row.TrimEnd('\r'))
            .Where(row => labels.Any(label => row.StartsWith(label + "|", StringComparison.Ordinal))).ToArray();
        if (rows.Length != labels.Length)
            throw new InvalidDataException("The linked role lacks the exact static observation.");
        var result = new string[labels.Length];
        for (int i = 0; i < labels.Length; i++)
        {
            string label = labels[i];
            string[] matches = rows.Where(row => row.StartsWith(label + "|", StringComparison.Ordinal)).ToArray();
            if (matches.Length != 1 ||
                !Regex.IsMatch(matches[0], @"\A" + label + @"\|[1-9][0-9]{2,8}\|[a-f0-9]{64}\z",
                    RegexOptions.CultureInvariant))
                throw new InvalidDataException("The linked role lacks the exact static observation.");
            result[i] = matches[0];
        }
        return result;
    }

    public static void Compile(string candle, string work, string wixTemp, string code)
    {
        if (!Guid.TryParseExact(code, "B", out Guid id) || id == Guid.Empty ||
            !string.Equals(id.ToString("B", CultureInfo.InvariantCulture).ToUpperInvariant(),
                code, StringComparison.Ordinal))
            throw new InvalidDataException("Internal proof package identifier must be canonical.");
        Run(candle, work, new[] {
            "-nologo", "-wx", "-arch", "x64", "-dProductCode=" + code,
            "-dProductVersion=5.0.3", "-out", "ComGu5.wixobj", "ComGu5.wxs",
        }, null, wixTemp, 65536, 65536, false, TimeSpan.FromMinutes(2)).GetAwaiter().GetResult();
    }

    public static void StageProvider(string python, string work, string script)
    {
        if (Path.GetFileName(script) != "stage-openai-provider.py")
            throw new InvalidDataException("The fixed OpenAI provider stage script is required.");
        Run(python, work, new[] {
            "-I", "-B", "-S", script, "--platform", "windows-amd64",
            "--out", Path.Combine(work, "provider-download"),
        }, null, null, 65536, 65536, false, TimeSpan.FromMinutes(8)).GetAwaiter().GetResult();
    }

    public static void BindStatic(string light, string work, string wixTemp, string payloads)
    {
        // The same suppressed ICE boundary as the existing private Preview package proof.
        // Never install or run validation actions under this static prototype's scope.
        Run(light, work, new[] {
            "-nologo", "-wx", "-sval", "-b", payloads, "-out", "ComGu5.msi", "ComGu5.wixobj",
        }, null, wixTemp, 65536, 65536, false, TimeSpan.FromMinutes(2)).GetAwaiter().GetResult();
    }

    public static string Project(string node, string work, string script, string input)
    {
        if (Path.GetFileName(script) != "verify_product_msi_readback.mjs")
            throw new InvalidDataException("A fixed internal projection module is required.");
        string output = Run(node, work, new[] { script }, input, null, 4096, 4096, true, TimeSpan.FromSeconds(30))
            .GetAwaiter().GetResult();
        const string result = @"\APRODUCT_MSI_STATIC_PASS msi_bytes=[1-9][0-9]{0,8} msi_sha256=[a-f0-9]{64} role_count=6 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN\r?\n\z";
        if (!Regex.IsMatch(output, result, RegexOptions.CultureInvariant))
            throw new InvalidDataException("The fixed product projection refused the observation.");
        return output.TrimEnd('\r', '\n');
    }
}
