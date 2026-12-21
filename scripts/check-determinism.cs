// Cross-run determinism smoke for Vitagene headless simulations.
//
// Runs short headless scenarios (genesis_phototroph, dark_starvation and a
// bounded s1_light_gradient slice) several times each and requires byte-identical
// `--report-json --no-timing` manifests plus identical canonical `state_hash`
// values. Works on Windows and Linux; CI runs the same script on both platforms
// and compares the resulting report directories byte-for-byte.
//
// Usage:
//   dotnet run --file scripts/check-determinism.cs [-- --binary <path>] [--out-dir <dir>]
//                                                   [--repeats <n>] [--root <path>] [--self-test]

using System.Diagnostics;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

return DeterminismChecker.Run(args);

internal static class DeterminismChecker
{
    private sealed record Scenario(string Name, string RelativePath, string[] ExtraArgs);

    private sealed class Options
    {
        public string? Binary { get; private set; }
        public string? OutDir { get; private set; }
        public string? Root { get; private set; }
        public int Repeats { get; private set; } = 3;
        public bool SelfTest { get; private set; }
        public bool ShowHelp { get; private set; }

        public static Options Parse(string[] args)
        {
            var options = new Options();
            for (var i = 0; i < args.Length; i++)
            {
                switch (args[i])
                {
                    case "--binary":
                        options.Binary = RequireValue(args, ref i, "--binary");
                        break;
                    case "--out-dir":
                        options.OutDir = RequireValue(args, ref i, "--out-dir");
                        break;
                    case "--root":
                        options.Root = RequireValue(args, ref i, "--root");
                        break;
                    case "--repeats":
                        var raw = RequireValue(args, ref i, "--repeats");
                        if (!int.TryParse(raw, out var repeats) || repeats < 2)
                        {
                            throw new ArgumentException("--repeats must be an integer >= 2");
                        }
                        options.Repeats = repeats;
                        break;
                    case "--self-test":
                        options.SelfTest = true;
                        break;
                    case "--help":
                    case "-h":
                        options.ShowHelp = true;
                        break;
                    default:
                        throw new ArgumentException($"unknown argument `{args[i]}` (try --help)");
                }
            }
            return options;
        }

        private static string RequireValue(string[] args, ref int index, string flag)
        {
            if (index + 1 >= args.Length)
            {
                throw new ArgumentException($"missing value for {flag}");
            }
            return args[++index];
        }
    }

    private static readonly Scenario[] DefaultScenarios =
    [
        new(
            "genesis_phototroph",
            "scenarios/genesis_phototroph.json",
            ["--ticks", "120"]),
        new(
            "dark_starvation",
            "scenarios/dark_starvation.json",
            ["--ticks", "140"]),
        new(
            "s1_light_gradient_short",
            "scenarios/s1_light_gradient.json",
            ["--width", "32", "--height", "32", "--cells", "8", "--ticks", "60"]),
    ];

    public static int Run(string[] args)
    {
        Options options;
        try
        {
            options = Options.Parse(args);
        }
        catch (ArgumentException error)
        {
            Console.Error.WriteLine($"determinism-check: {error.Message}");
            return 2;
        }

        if (options.ShowHelp)
        {
            PrintHelp();
            return 0;
        }

        if (options.SelfTest)
        {
            return RunSelfTest();
        }

        try
        {
            var root = ResolveRoot(options.Root);
            var binary = ResolveBinary(root, options.Binary);
            var outDir = options.OutDir is null
                ? null
                : Path.GetFullPath(Path.Combine(root, options.OutDir));

            Console.WriteLine(
                $"determinism-check: binary={Path.GetRelativePath(root, binary).Replace('\\', '/')}, " +
                $"scenarios={DefaultScenarios.Length}, repeats={options.Repeats}");

            var workDir = Path.Combine(
                Path.GetTempPath(),
                "vitagene-determinism-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(workDir);
            try
            {
                foreach (var scenario in DefaultScenarios)
                {
                    var scenarioPath = Path.Combine(root, "assets", scenario.RelativePath);
                    if (!File.Exists(scenarioPath))
                    {
                        throw new FileNotFoundException(
                            $"scenario file not found: {scenario.RelativePath}",
                            scenarioPath);
                    }

                    var reports = new List<byte[]>();
                    var hashes = new List<string>();
                    for (var repeat = 1; repeat <= options.Repeats; repeat++)
                    {
                        var reportPath = Path.Combine(workDir, $"{scenario.Name}-r{repeat}.json");
                        var runArgs = new List<string>
                        {
                            "--scenario", scenario.RelativePath,
                        };
                        runArgs.AddRange(scenario.ExtraArgs);
                        runArgs.AddRange(
                        [
                            "--summary-every", "0",
                            "--no-timing",
                            "--report-json", reportPath,
                        ]);

                        var (exitCode, stdout, stderr) = RunHeadless(binary, Path.Combine(root, "assets"), runArgs);
                        if (exitCode != 0)
                        {
                            Console.Error.WriteLine(
                                $"determinism-check: {scenario.Name} repeat {repeat} failed with exit code {exitCode}");
                            if (!string.IsNullOrWhiteSpace(stdout))
                            {
                                Console.Error.WriteLine(stdout.TrimEnd());
                            }
                            if (!string.IsNullOrWhiteSpace(stderr))
                            {
                                Console.Error.WriteLine(stderr.TrimEnd());
                            }
                            return 1;
                        }
                        if (!File.Exists(reportPath))
                        {
                            Console.Error.WriteLine(
                                $"determinism-check: {scenario.Name} repeat {repeat} did not write `{reportPath}`");
                            return 1;
                        }

                        var bytes = File.ReadAllBytes(reportPath);
                        var hash = ExtractStateHash(bytes, scenario.Name, repeat);
                        reports.Add(bytes);
                        hashes.Add(hash);
                    }

                    var mismatch = CompareRuns(reports, hashes);
                    if (mismatch is not null)
                    {
                        Console.Error.WriteLine($"determinism-check: {scenario.Name}: {mismatch}");
                        return 1;
                    }

                    if (outDir is not null)
                    {
                        Directory.CreateDirectory(outDir);
                        File.WriteAllBytes(Path.Combine(outDir, $"{scenario.Name}.json"), reports[0]);
                    }

                    var digest = Convert.ToHexString(SHA256.HashData(reports[0])).ToLowerInvariant();
                    Console.WriteLine(
                        $"determinism-check: OK {scenario.Name} " +
                        $"({options.Repeats} byte-identical reports, state_hash={hashes[0]}, sha256={digest[..16]})");
                }
            }
            finally
            {
                TryDeleteDirectory(workDir);
            }
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"determinism-check: {error.Message}");
            return 2;
        }

        return 0;
    }

    private static void PrintHelp()
    {
        Console.WriteLine(
            """
            Usage: dotnet run --file scripts/check-determinism.cs [-- options]

            Options:
              --binary <path>   vitagene-headless executable (default: auto-detect target/debug or target/release)
              --out-dir <dir>   write one canonical report per scenario for cross-platform comparison
              --repeats <n>     number of runs per scenario (default: 3, minimum: 2)
              --root <path>     repository root (default: nearest parent with rust-toolchain.toml and assets/scenarios/)
              --self-test       verify report comparison and state_hash extraction logic
              --help, -h        show this help
            """);
    }

    private static string ResolveRoot(string? explicitRoot)
    {
        if (!string.IsNullOrWhiteSpace(explicitRoot))
        {
            var full = Path.GetFullPath(explicitRoot);
            if (!Directory.Exists(full))
            {
                throw new DirectoryNotFoundException($"root directory does not exist: {full}");
            }
            return full;
        }

        var current = Path.GetFullPath(Directory.GetCurrentDirectory());
        while (!string.IsNullOrEmpty(current))
        {
            if (File.Exists(Path.Combine(current, "rust-toolchain.toml"))
                && Directory.Exists(Path.Combine(current, "assets", "scenarios")))
            {
                return current;
            }
            var parent = Directory.GetParent(current);
            if (parent is null)
            {
                break;
            }
            current = parent.FullName;
        }

        var workspace = Environment.GetEnvironmentVariable("GITHUB_WORKSPACE");
        if (!string.IsNullOrWhiteSpace(workspace)
            && File.Exists(Path.Combine(workspace, "rust-toolchain.toml"))
            && Directory.Exists(Path.Combine(workspace, "assets", "scenarios")))
        {
            return Path.GetFullPath(workspace);
        }

        throw new InvalidOperationException(
            "could not locate repository root; run from the repository root or pass --root <path>");
    }

    private static string ResolveBinary(string root, string? explicitBinary)
    {
        if (!string.IsNullOrWhiteSpace(explicitBinary))
        {
            var candidate = Path.IsPathRooted(explicitBinary)
                ? explicitBinary
                : Path.GetFullPath(Path.Combine(root, explicitBinary));
            if (!File.Exists(candidate))
            {
                throw new FileNotFoundException($"headless binary not found: {candidate}");
            }
            return candidate;
        }

        var fileName = OperatingSystem.IsWindows()
            ? "vitagene-headless.exe"
            : "vitagene-headless";
        var candidates = new[]
        {
            Path.Combine(root, "target", "debug", fileName),
            Path.Combine(root, "target", "release", fileName),
        };
        foreach (var candidate in candidates)
        {
            if (File.Exists(candidate))
            {
                return candidate;
            }
        }

        throw new FileNotFoundException(
            "vitagene-headless binary not found in target/debug or target/release; " +
            "build it first (`cargo build -p vitagene-headless`) or pass --binary <path>");
    }

    private static (int ExitCode, string Stdout, string Stderr) RunHeadless(
        string binary,
        string workingDirectory,
        IReadOnlyList<string> runArgs)
    {
        var startInfo = new ProcessStartInfo
        {
            FileName = binary,
            WorkingDirectory = workingDirectory,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
        };
        foreach (var argument in runArgs)
        {
            startInfo.ArgumentList.Add(argument);
        }

        using var process = Process.Start(startInfo)
            ?? throw new InvalidOperationException($"failed to start `{binary}`");
        var stdoutTask = process.StandardOutput.ReadToEndAsync();
        var stderrTask = process.StandardError.ReadToEndAsync();
        if (!process.WaitForExit(milliseconds: 300_000))
        {
            try
            {
                process.Kill(entireProcessTree: true);
            }
            catch (InvalidOperationException)
            {
                // Process already exited.
            }
            throw new TimeoutException($"headless run timed out after 300s: {string.Join(' ', runArgs)}");
        }
        process.WaitForExit();
        return (process.ExitCode, stdoutTask.GetAwaiter().GetResult(), stderrTask.GetAwaiter().GetResult());
    }

    private static string ExtractStateHash(byte[] reportBytes, string scenarioName, int repeat)
    {
        try
        {
            using var document = JsonDocument.Parse(reportBytes);
            if (!document.RootElement.TryGetProperty("state_hash", out var hashElement)
                || hashElement.ValueKind != JsonValueKind.String)
            {
                throw new InvalidDataException(
                    $"{scenarioName} repeat {repeat}: report has no string `state_hash` field");
            }
            var hash = hashElement.GetString() ?? string.Empty;
            if (hash.Length != 64 || !hash.All(Uri.IsHexDigit))
            {
                throw new InvalidDataException(
                    $"{scenarioName} repeat {repeat}: `state_hash` is not a 64-char hex digest: `{hash}`");
            }
            return hash.ToLowerInvariant();
        }
        catch (JsonException error)
        {
            throw new InvalidDataException(
                $"{scenarioName} repeat {repeat}: report is not valid JSON: {error.Message}",
                error);
        }
    }

    private static string? CompareRuns(IReadOnlyList<byte[]> reports, IReadOnlyList<string> hashes)
    {
        if (reports.Count < 2 || reports.Count != hashes.Count)
        {
            return "comparison requires at least two reports and matching hashes";
        }

        for (var i = 1; i < reports.Count; i++)
        {
            if (!hashes[i].Equals(hashes[0], StringComparison.Ordinal))
            {
                return $"state_hash mismatch between run 1 ({hashes[0]}) and run {i + 1} ({hashes[i]})";
            }
            if (!reports[i].AsSpan().SequenceEqual(reports[0]))
            {
                return $"report bytes differ between run 1 and run {i + 1}";
            }
        }
        return null;
    }

    private static int RunSelfTest()
    {
        var hashA = new string('a', 64);
        var hashB = new string('b', 64);
        var reportA = Encoding.UTF8.GetBytes(
            $"{{\"schema\":\"vitagene.run-manifest\",\"state_hash\":\"{hashA}\"}}\n");
        var reportB = Encoding.UTF8.GetBytes(
            $"{{\"schema\":\"vitagene.run-manifest\",\"state_hash\":\"{hashB}\"}}\n");
        var reportWithExtraField = Encoding.UTF8.GetBytes(
            $"{{\"schema\":\"vitagene.run-manifest\",\"state_hash\":\"{hashA}\",\"runtime\":null}}\n");

        if (ExtractStateHash(reportA, "selftest", 1) != hashA)
        {
            Console.Error.WriteLine("determinism-check self-test failed: hash extraction");
            return 1;
        }
        if (CompareRuns([reportA, reportA], [hashA, hashA]) is not null)
        {
            Console.Error.WriteLine("determinism-check self-test failed: identical reports rejected");
            return 1;
        }
        if (CompareRuns([reportA, reportB], [hashA, hashB]) is null)
        {
            Console.Error.WriteLine("determinism-check self-test failed: state_hash mismatch accepted");
            return 1;
        }
        if (CompareRuns([reportA, reportWithExtraField], [hashA, hashA]) is null)
        {
            Console.Error.WriteLine("determinism-check self-test failed: report byte mismatch accepted");
            return 1;
        }
        if (DefaultScenarios.Length < 3
            || !DefaultScenarios.Any(s => s.Name == "genesis_phototroph")
            || !DefaultScenarios.Any(s => s.Name == "dark_starvation")
            || !DefaultScenarios.Any(s => s.Name == "s1_light_gradient_short"))
        {
            Console.Error.WriteLine("determinism-check self-test failed: required scenarios missing");
            return 1;
        }

        Console.WriteLine(
            "determinism-check self-test: PASS (byte comparison, state_hash extraction, scenario set)");
        return 0;
    }

    private static void TryDeleteDirectory(string path)
    {
        try
        {
            if (Directory.Exists(path))
            {
                Directory.Delete(path, recursive: true);
            }
        }
        catch (IOException)
        {
            // Best-effort cleanup of temporary report artifacts.
        }
        catch (UnauthorizedAccessException)
        {
            // Best-effort cleanup of temporary report artifacts.
        }
    }
}
