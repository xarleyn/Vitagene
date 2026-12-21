// Scientific corpus golden checker for Vitagene headless runs (VIT-99).
//
// Default mode checks tests/scientific-corpus/corpus.json and all committed
// goldens against a fresh set of deterministic headless runs. It validates
// index versions, input hashes and BLAKE3 artifact index integrity, runs each
// case in a clean temporary directory with repo-relative inputs, normalizes
// only documented path fields, and compares canonical artifacts byte-for-byte
// (no tolerances, no auto-bless).
//
// Usage:
//   dotnet run --file scripts/check-scientific-corpus.cs [-- --binary <path>] [--root <path>]
//   dotnet run --file scripts/check-scientific-corpus.cs -- --self-test
//   dotnet run --file scripts/check-scientific-corpus.cs -- --update
//
// `--update` is an explicit maintainer action and is refused when CI-related
// environment variables (CI, GITHUB_ACTIONS, GITLAB_CI, TF_BUILD) are active.

using System.Diagnostics;
using System.Globalization;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

return ScientificCorpusChecker.Run(args);

internal static class ScientificCorpusChecker
{
    private const string CorpusDir = "tests/scientific-corpus";
    private const string CorpusFile = "corpus.json";
    private const string HashesFile = "hashes.blake3";
    private const string GoldensDir = "goldens";
    private const string InputsDir = "inputs";
    private const string CorpusSchema = "vitagene.scientific-corpus";
    private const int CorpusSchemaVersion = 1;
    private const int RunProcessTimeoutMs = 120_000;

    private static readonly JsonSerializerOptions CompactJsonOptions = new()
    {
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
        WriteIndented = false,
    };

    private static readonly HashSet<string> AllowedExtraFlags =
    [
        "--width",
        "--height",
        "--cells",
        "--max-cells",
    ];

    private static readonly string[] SummaryCounterFields =
    [
        "births",
        "deaths",
        "replication_starts",
        "replication_rejections",
        "division_attempts",
        "division_rejections",
        "mutation_events",
        "vm_ticks",
        "vm_instructions",
        "vm_faults",
        "metabolic_applied",
        "metabolic_rejected",
        "metabolic_deduplicated",
        "unsupported_actions",
        "chemistry_steps",
        "metabolism_steps",
        "evolution_steps",
        "physics_steps",
        "stats_samples",
    ];

    private sealed class CorpusError : Exception
    {
        public CorpusError(string message) : base(message) { }
    }

    private sealed class Options
    {
        public string? Binary { get; private set; }
        public string? Root { get; private set; }
        public bool Update { get; private set; }
        public bool DryRun { get; private set; }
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
                    case "--root":
                        options.Root = RequireValue(args, ref i, "--root");
                        break;
                    case "--update":
                        options.Update = true;
                        break;
                    case "--dry-run":
                        options.DryRun = true;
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
            if (options.Update && options.SelfTest)
            {
                throw new ArgumentException("--update and --self-test cannot be combined");
            }
            if (options.DryRun && !options.Update)
            {
                throw new ArgumentException("--dry-run requires --update");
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

    private sealed record EngineDef(
        string Name,
        string Version,
        int IsaVersion,
        int GenomeFormatVersion,
        int ProtocolSchemaVersion,
        string RunManifestSchema,
        int RunManifestSchemaVersion,
        string MetricsSchema,
        int MetricsSchemaVersion,
        string ReplaySchema,
        int ReplaySchemaVersion,
        string HashChecksSchema,
        int HashChecksSchemaVersion,
        string StateHashAlgorithm);

    private sealed record InputDef(string Kind, string Path, string Blake3);

    private sealed record ArtifactRef(string Path, string Blake3, long SizeBytes);

    private sealed record CheckpointDef(ulong Tick, int HashEvery);

    private sealed record CaseDef(
        string Id,
        string Description,
        string Scenario,
        string Genome,
        ulong Seed,
        ulong Ticks,
        int HashEvery,
        List<string> Args,
        CheckpointDef? Checkpoint,
        List<ArtifactRef> Artifacts);

    private sealed record CorpusDef(
        string Description,
        EngineDef Engine,
        List<ulong> Seeds,
        List<InputDef> Inputs,
        List<CaseDef> Cases);

    private sealed record ProcessResult(int ExitCode, string Stdout, string Stderr);

    private sealed record HashCheckEntry(ulong Tick, string Hash);

    private sealed record SimulationOutputs(
        JsonObject Manifest,
        byte[] ManifestBytes,
        string StateHash,
        byte[] MetricsBytes,
        JsonObject Metrics,
        byte[] ReplayBytes,
        JsonObject ReplayHeader,
        List<JsonObject> ReplayRecords,
        byte[] HashChecksBytes,
        JsonObject HashChecks,
        List<HashCheckEntry> HashCheckEntries,
        string ManifestPath,
        string HashChecksPath);

    private sealed record JsonDiff(
        string Path,
        string? Tick,
        string Expected,
        string Actual);

    private sealed record ArtifactMismatch(
        int ByteOffset,
        int Line,
        int Column,
        int? ExpectedByte,
        int? ActualByte,
        int ExpectedLength,
        int ActualLength,
        string? FieldPath,
        string? Tick,
        string? ExpectedValue,
        string? ActualValue,
        string ExpectedLine,
        string ActualLine);

    private sealed record UpdateResult(
        int Cases,
        int Artifacts,
        int Added,
        int Changed,
        int Unchanged,
        int Removed,
        List<string> Changes,
        bool CorpusChanged,
        bool HashesChanged);

    private sealed record CheckResult(int Cases, int Artifacts, long ElapsedMs);

    public static int Run(string[] args)
    {
        Options options;
        try
        {
            options = Options.Parse(args);
        }
        catch (ArgumentException error)
        {
            Console.Error.WriteLine($"scientific-corpus: {error.Message}");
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

        if (options.Update)
        {
            var ciReason = CiGuardReason();
            if (ciReason is not null)
            {
                Console.Error.WriteLine(
                    $"scientific-corpus: refusing --update in CI environment ({ciReason}); " +
                    "CI must verify committed goldens only");
                return 2;
            }
        }

        try
        {
            var root = ResolveRoot(options.Root);
            var binary = ResolveBinary(root, options.Binary);
            var started = Stopwatch.StartNew();
            if (options.Update)
            {
                var result = UpdateCorpus(root, binary, options.DryRun);
                var mode = options.DryRun ? "dry-run (no files written)" : "complete";
                Console.WriteLine(
                    $"scientific-corpus: update {mode}: {result.Cases} cases, {result.Artifacts} artifacts " +
                    $"(added {result.Added}, changed {result.Changed}, unchanged {result.Unchanged}, removed {result.Removed}; " +
                    $"corpus.json {(result.CorpusChanged ? "updated" : "unchanged")}, " +
                    $"hashes.blake3 {(result.HashesChanged ? "updated" : "unchanged")}; {started.ElapsedMilliseconds} ms)");
                if (result.Changes.Count == 0)
                {
                    Console.WriteLine("scientific-corpus: no artifact changes");
                }
                else
                {
                    foreach (var change in result.Changes)
                    {
                        Console.WriteLine(change);
                    }
                }
            }
            else
            {
                var result = CheckCorpus(root, binary);
                Console.WriteLine(
                    $"scientific-corpus: check passed: {result.Cases} cases, {result.Artifacts} artifacts, " +
                    $"{result.ElapsedMs} ms");
            }
            return 0;
        }
        catch (CorpusError error)
        {
            Console.Error.WriteLine($"scientific-corpus: {error.Message}");
            return 1;
        }
        catch (IOException error)
        {
            Console.Error.WriteLine($"scientific-corpus: I/O error: {error.Message}");
            return 1;
        }
        catch (UnauthorizedAccessException error)
        {
            Console.Error.WriteLine($"scientific-corpus: access error: {error.Message}");
            return 1;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"scientific-corpus: unexpected error: {error}");
            return 1;
        }
    }

    private static void PrintHelp()
    {
        Console.WriteLine(
            """
            Usage: dotnet run --file scripts/check-scientific-corpus.cs -- [OPTIONS]

            Default mode (check): validate tests/scientific-corpus/corpus.json,
            input pins, BLAKE3 artifact index and every golden; run each pinned
            case with a clean temporary output directory; compare canonical
            artifacts byte-for-byte.

            Options:
              --binary <path>  vitagene-headless binary (default: target/debug/vitagene-headless[.exe])
              --root <path>    repository root (default: nearest parent with rust-toolchain.toml)
              --update         explicit maintainer mode: run all cases, then atomically rewrite
                               goldens, hashes.blake3 and corpus.json; refused in CI
              --dry-run        with --update: run all cases and print the change summary without
                               writing any files
              --self-test      run checker unit self-tests (BLAKE3 vectors, normalization, diffing)
              --help, -h       show this help

            Exit codes: 0 success, 1 check/validation failure, 2 argument/CI-guard refusal.
            """);
    }

    private static string ResolveRoot(string? explicitRoot)
    {
        if (!string.IsNullOrWhiteSpace(explicitRoot))
        {
            var full = Path.GetFullPath(explicitRoot);
            if (!Directory.Exists(full))
            {
                throw new CorpusError($"root directory does not exist: {full}");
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

        throw new CorpusError(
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
                throw new CorpusError($"headless binary not found: {candidate}");
            }
            return Path.GetFullPath(candidate);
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

        throw new CorpusError(
            "vitagene-headless binary not found in target/debug or target/release; " +
            "build it first (`cargo build -p vitagene-headless`) or pass --binary <path>");
    }

    private static string? CiGuardReason()
    {
        return CiGuardReason(Environment.GetEnvironmentVariable);
    }

    private static string? CiGuardReason(Func<string, string?> getEnvironmentVariable)
    {
        foreach (var name in new[] { "CI", "GITHUB_ACTIONS", "GITLAB_CI", "TF_BUILD" })
        {
            var value = getEnvironmentVariable(name);
            if (!string.IsNullOrWhiteSpace(value)
                && value != "0"
                && !value.Equals("false", StringComparison.OrdinalIgnoreCase))
            {
                return $"{name}={value}";
            }
        }
        return null;
    }

    // ---------------------------------------------------------------------
    // Check / update orchestration
    // ---------------------------------------------------------------------

    private static CheckResult CheckCorpus(string root, string binary)
    {
        var started = Stopwatch.StartNew();
        var corpusRoot = Path.Combine(root, "tests", "scientific-corpus");
        var corpus = LoadCorpusDefinitions(root, corpusRoot, forUpdate: false);
        ValidateGoldenIndex(root, corpusRoot, corpus);

        var workDir = CreateCleanWorkDir();
        try
        {
            var totalArtifacts = 0;
            foreach (var caseDef in corpus.Cases)
            {
                var (artifacts, _) = GenerateCase(root, binary, corpus.Engine, caseDef, workDir);
                var expectedNames = ExpectedArtifactNames(caseDef);
                if (!artifacts.Keys.OrderBy(x => x, StringComparer.Ordinal)
                        .SequenceEqual(expectedNames, StringComparer.Ordinal))
                {
                    throw new CorpusError(
                        $"case '{caseDef.Id}' generated artifacts " +
                        $"[{string.Join(", ", artifacts.Keys.OrderBy(x => x, StringComparer.Ordinal))}] " +
                        $"but index expects [{string.Join(", ", expectedNames)}]");
                }

                foreach (var artifactName in expectedNames)
                {
                    var goldenPath = Path.Combine(corpusRoot, GoldensDir, caseDef.Id, artifactName);
                    if (!File.Exists(goldenPath))
                    {
                        throw new CorpusError(
                            $"case '{caseDef.Id}' missing golden artifact `{GoldensRootRelative(caseDef.Id, artifactName)}`");
                    }
                    var expectedBytes = File.ReadAllBytes(goldenPath);
                    var actualBytes = artifacts[artifactName];
                    var mismatch = CompareArtifactBytes(expectedBytes, actualBytes);
                    if (mismatch is not null)
                    {
                        throw new CorpusError(FormatMismatch(caseDef, artifactName, mismatch));
                    }
                    totalArtifacts++;
                }
            }
            started.Stop();
            return new CheckResult(corpus.Cases.Count, totalArtifacts, started.ElapsedMilliseconds);
        }
        finally
        {
            CleanupDirectory(workDir);
        }
    }

    private static UpdateResult UpdateCorpus(string root, string binary, bool dryRun)
    {
        var corpusRoot = Path.Combine(root, "tests", "scientific-corpus");
        var corpus = LoadCorpusDefinitions(root, corpusRoot, forUpdate: true);

        var workDir = CreateCleanWorkDir();
        var generatedByCase = new Dictionary<string, Dictionary<string, byte[]>>(StringComparer.Ordinal);
        try
        {
            foreach (var caseDef in corpus.Cases)
            {
                var (artifacts, _) = GenerateCase(root, binary, corpus.Engine, caseDef, workDir);
                var expectedNames = ExpectedArtifactNames(caseDef);
                if (!artifacts.Keys.OrderBy(x => x, StringComparer.Ordinal)
                        .SequenceEqual(expectedNames, StringComparer.Ordinal))
                {
                    throw new CorpusError(
                        $"case '{caseDef.Id}' artifact set mismatch while preparing update");
                }
                generatedByCase[caseDef.Id] = artifacts;
            }

            var (newCorpusBytes, newHashesBytes) = BuildIndexFiles(corpus, generatedByCase);
            var corpusPath = Path.Combine(corpusRoot, CorpusFile);
            var hashesPath = Path.Combine(corpusRoot, HashesFile);
            var goldensPath = Path.Combine(corpusRoot, GoldensDir);

            var oldCorpusBytes = File.Exists(corpusPath) ? File.ReadAllBytes(corpusPath) : null;
            var oldHashesBytes = File.Exists(hashesPath) ? File.ReadAllBytes(hashesPath) : null;
            var oldGoldenFiles = ListRelativeFiles(corpusRoot, goldensPath);
            var newGoldenFiles = new SortedDictionary<string, byte[]>(StringComparer.Ordinal);
            foreach (var caseDef in corpus.Cases)
            {
                foreach (var artifactName in ExpectedArtifactNames(caseDef))
                {
                    var rel = $"{GoldensDir}/{caseDef.Id}/{artifactName}";
                    newGoldenFiles[rel] = generatedByCase[caseDef.Id][artifactName];
                }
            }

            var changes = new List<string>();
            int added = 0, changed = 0, unchanged = 0, removed = 0;
            foreach (var (rel, bytes) in newGoldenFiles)
            {
                if (!oldGoldenFiles.TryGetValue(rel, out var oldBytes))
                {
                    added++;
                    changes.Add(
                        $"added {rel} (blake3 {Blake3.HashHex(bytes)}, {bytes.Length} bytes)");
                }
                else if (!oldBytes.AsSpan().SequenceEqual(bytes))
                {
                    changed++;
                    changes.Add(
                        $"changed {rel} (blake3 {Blake3.HashHex(oldBytes)} -> {Blake3.HashHex(bytes)})");
                }
                else
                {
                    unchanged++;
                }
            }
            foreach (var rel in oldGoldenFiles.Keys.OrderBy(x => x, StringComparer.Ordinal))
            {
                if (!newGoldenFiles.ContainsKey(rel))
                {
                    removed++;
                    changes.Add($"removed {rel}");
                }
            }

            var corpusChanged = oldCorpusBytes is null || !oldCorpusBytes.AsSpan().SequenceEqual(newCorpusBytes);
            var hashesChanged = oldHashesBytes is null || !oldHashesBytes.AsSpan().SequenceEqual(newHashesBytes);
            if (corpusChanged)
            {
                changes.Add("index updated: tests/scientific-corpus/corpus.json");
            }
            if (hashesChanged)
            {
                changes.Add("index updated: tests/scientific-corpus/hashes.blake3");
            }

            if (dryRun)
            {
                return new UpdateResult(
                    corpus.Cases.Count,
                    newGoldenFiles.Count,
                    added,
                    changed,
                    unchanged,
                    removed,
                    changes,
                    corpusChanged,
                    hashesChanged);
            }

            // Prepare the complete replacement tree before touching the live goldens/index.
            var stageDir = Path.Combine(corpusRoot, $".update-staging-{Guid.NewGuid():N}");
            var backupDir = Path.Combine(corpusRoot, $".goldens-backup-{Guid.NewGuid():N}");
            Directory.CreateDirectory(stageDir);
            try
            {
                foreach (var (rel, bytes) in newGoldenFiles)
                {
                    var stagedPath = Path.Combine(stageDir, rel.Replace('/', Path.DirectorySeparatorChar));
                    Directory.CreateDirectory(Path.GetDirectoryName(stagedPath)!);
                    File.WriteAllBytes(stagedPath, bytes);
                }
                File.WriteAllBytes(Path.Combine(stageDir, CorpusFile), newCorpusBytes);
                File.WriteAllBytes(Path.Combine(stageDir, HashesFile), newHashesBytes);

                CommitUpdate(
                    stageDir,
                    backupDir,
                    goldensPath,
                    corpusPath,
                    hashesPath,
                    oldCorpusBytes,
                    oldHashesBytes);
            }
            finally
            {
                CleanupDirectory(stageDir);
                CleanupDirectory(backupDir);
            }

            return new UpdateResult(
                corpus.Cases.Count,
                newGoldenFiles.Count,
                added,
                changed,
                unchanged,
                removed,
                changes,
                corpusChanged,
                hashesChanged);
        }
        finally
        {
            CleanupDirectory(workDir);
        }
    }

    private static void CommitUpdate(
        string stageDir,
        string backupDir,
        string goldensPath,
        string corpusPath,
        string hashesPath,
        byte[]? oldCorpusBytes,
        byte[]? oldHashesBytes)
    {
        var stagedGoldens = Path.Combine(stageDir, GoldensDir);
        var stagedCorpus = Path.Combine(stageDir, CorpusFile);
        var stagedHashes = Path.Combine(stageDir, HashesFile);
        var movedOldGoldens = false;
        var movedNewGoldens = false;
        var movedHashes = false;
        try
        {
            if (Directory.Exists(goldensPath))
            {
                Directory.Move(goldensPath, backupDir);
                movedOldGoldens = true;
            }
            Directory.Move(stagedGoldens, goldensPath);
            movedNewGoldens = true;

            File.Move(stagedHashes, hashesPath, overwrite: true);
            movedHashes = true;
            File.Move(stagedCorpus, corpusPath, overwrite: true);
        }
        catch
        {
            // Best-effort rollback to the previous complete set.
            try
            {
                if (movedNewGoldens && Directory.Exists(goldensPath))
                {
                    Directory.Delete(goldensPath, recursive: true);
                }
                if (movedOldGoldens && Directory.Exists(backupDir))
                {
                    Directory.Move(backupDir, goldensPath);
                }
                if (movedHashes)
                {
                    if (oldHashesBytes is null)
                    {
                        File.Delete(hashesPath);
                    }
                    else
                    {
                        File.WriteAllBytes(hashesPath, oldHashesBytes);
                    }
                }
                if (oldCorpusBytes is null)
                {
                    if (File.Exists(corpusPath))
                    {
                        File.Delete(corpusPath);
                    }
                }
                else
                {
                    File.WriteAllBytes(corpusPath, oldCorpusBytes);
                }
            }
            catch
            {
                // Preserve the original failure below.
            }
            throw;
        }

        if (movedOldGoldens)
        {
            CleanupDirectory(backupDir);
        }
    }

    private static Dictionary<string, byte[]> ListRelativeFiles(string baseDir, string directory)
    {
        var files = new Dictionary<string, byte[]>(StringComparer.Ordinal);
        if (!Directory.Exists(directory))
        {
            return files;
        }
        foreach (var path in Directory.GetFiles(directory, "*", SearchOption.AllDirectories))
        {
            var rel = Path.GetRelativePath(baseDir, path).Replace('\\', '/');
            files[rel] = File.ReadAllBytes(path);
        }
        return files;
    }

    // ---------------------------------------------------------------------
    // Index parsing and validation
    // ---------------------------------------------------------------------

    private static CorpusDef LoadCorpusDefinitions(string root, string corpusRoot, bool forUpdate)
    {
        var corpusPath = Path.Combine(corpusRoot, CorpusFile);
        if (!File.Exists(corpusPath))
        {
            throw new CorpusError(
                $"missing corpus index `{CorpusDir}/{CorpusFile}`" +
                (forUpdate ? "; create the index definitions before running --update" : ""));
        }

        JsonObject rootNode;
        try
        {
            rootNode = AsObject(JsonNode.Parse(File.ReadAllText(corpusPath)), CorpusFile);
        }
        catch (JsonException error)
        {
            throw new CorpusError($"failed to parse `{CorpusDir}/{CorpusFile}`: {error.Message}");
        }
        RequireOnlyKeys(
            rootNode,
            ["schema", "schema_version", "description", "engine", "seeds", "inputs", "cases"],
            CorpusFile);

        var schema = GetString(rootNode, "schema", CorpusFile);
        if (schema != CorpusSchema)
        {
            throw new CorpusError($"corpus schema must be `{CorpusSchema}`, got `{schema}`");
        }
        var schemaVersion = GetInt(rootNode, "schema_version", CorpusFile);
        if (schemaVersion != CorpusSchemaVersion)
        {
            throw new CorpusError(
                $"corpus schema_version must be {CorpusSchemaVersion}, got {schemaVersion}");
        }
        var description = GetString(rootNode, "description", CorpusFile);

        var engine = ParseEngine(AsObject(rootNode["engine"], "engine"));
        var seeds = ParseSeeds(AsArray(rootNode["seeds"], "seeds"));
        var inputs = ParseInputs(root, corpusRoot, rootNode, engine, forUpdate);
        var cases = ParseCases(rootNode, engine, inputs, seeds, forUpdate);
        if (cases.Count < 5)
        {
            throw new CorpusError($"corpus must pin at least 5 cases, got {cases.Count}");
        }

        return new CorpusDef(description, engine, seeds, inputs, cases);
    }

    private static EngineDef ParseEngine(JsonObject engine)
    {
        RequireOnlyKeys(
            engine,
            [
                "name",
                "version",
                "isa_version",
                "genome_format_version",
                "protocol_schema_version",
                "run_manifest_schema",
                "run_manifest_schema_version",
                "metrics_schema",
                "metrics_schema_version",
                "replay_schema",
                "replay_schema_version",
                "hash_checks_schema",
                "hash_checks_schema_version",
                "state_hash_algorithm",
            ],
            "engine");
        var def = new EngineDef(
            GetString(engine, "name", "engine"),
            GetString(engine, "version", "engine"),
            GetInt(engine, "isa_version", "engine"),
            GetInt(engine, "genome_format_version", "engine"),
            GetInt(engine, "protocol_schema_version", "engine"),
            GetString(engine, "run_manifest_schema", "engine"),
            GetInt(engine, "run_manifest_schema_version", "engine"),
            GetString(engine, "metrics_schema", "engine"),
            GetInt(engine, "metrics_schema_version", "engine"),
            GetString(engine, "replay_schema", "engine"),
            GetInt(engine, "replay_schema_version", "engine"),
            GetString(engine, "hash_checks_schema", "engine"),
            GetInt(engine, "hash_checks_schema_version", "engine"),
            GetString(engine, "state_hash_algorithm", "engine"));
        if (def.Name != "vitagene-headless")
        {
            throw new CorpusError($"engine.name must be `vitagene-headless`, got `{def.Name}`");
        }
        if (string.IsNullOrWhiteSpace(def.Version))
        {
            throw new CorpusError("engine.version must be non-empty");
        }
        if (def.IsaVersion != 1)
        {
            throw new CorpusError($"unsupported engine.isa_version {def.IsaVersion}; expected 1");
        }
        if (def.GenomeFormatVersion != 1)
        {
            throw new CorpusError(
                $"unsupported engine.genome_format_version {def.GenomeFormatVersion}; expected 1");
        }
        if (def.ProtocolSchemaVersion != 1)
        {
            throw new CorpusError(
                $"unsupported engine.protocol_schema_version {def.ProtocolSchemaVersion}; expected 1");
        }
        if (def.RunManifestSchema != "vitagene.run-manifest" || def.RunManifestSchemaVersion != 1)
        {
            throw new CorpusError("unsupported run manifest schema/version in corpus index");
        }
        if (def.MetricsSchema != "vitagene.metrics-series" || def.MetricsSchemaVersion != 1)
        {
            throw new CorpusError("unsupported metrics schema/version in corpus index");
        }
        if (def.ReplaySchema != "vitagene.replay-journal" || def.ReplaySchemaVersion != 1)
        {
            throw new CorpusError("unsupported replay schema/version in corpus index");
        }
        if (def.HashChecksSchema != "vitagene.hash-checks" || def.HashChecksSchemaVersion != 1)
        {
            throw new CorpusError("unsupported hash-checks schema/version in corpus index");
        }
        if (def.StateHashAlgorithm != "blake3-256")
        {
            throw new CorpusError(
                $"unsupported engine.state_hash_algorithm `{def.StateHashAlgorithm}`; expected blake3-256");
        }
        return def;
    }

    private static List<ulong> ParseSeeds(JsonArray array)
    {
        var seeds = new List<ulong>();
        foreach (var item in array)
        {
            if (item is null)
            {
                throw new CorpusError("seeds[] entries must be unsigned integers");
            }
            seeds.Add(ParseUlongNode(item, "seeds[]"));
        }
        if (seeds.Count == 0)
        {
            throw new CorpusError("seeds must not be empty");
        }
        for (var i = 1; i < seeds.Count; i++)
        {
            if (seeds[i] <= seeds[i - 1])
            {
                throw new CorpusError(
                    $"seeds must be strictly ascending and unique (at index {i})");
            }
        }
        return seeds;
    }

    private static List<InputDef> ParseInputs(
        string root,
        string corpusRoot,
        JsonObject rootNode,
        EngineDef engine,
        bool forUpdate)
    {
        var array = AsArray(rootNode["inputs"], "inputs");
        var inputs = new List<InputDef>();
        var seenPaths = new HashSet<string>(StringComparer.Ordinal);
        foreach (var item in array)
        {
            var obj = AsObject(item, "inputs[]");
            RequireOnlyKeys(obj, ["kind", "path", "blake3"], "inputs[]");
            var kind = GetString(obj, "kind", "inputs[]");
            if (kind != "scenario" && kind != "genome")
            {
                throw new CorpusError($"inputs[] kind must be scenario or genome, got `{kind}`");
            }
            var path = ValidateRepoRelativePath(GetString(obj, "path", "inputs[]"), "inputs[].path");
            if (kind == "scenario" && !path.EndsWith(".json", StringComparison.Ordinal))
            {
                throw new CorpusError($"scenario input `{path}` must end with .json");
            }
            if (kind == "genome" && !path.EndsWith(".asm", StringComparison.Ordinal))
            {
                throw new CorpusError($"genome input `{path}` must end with .asm");
            }
            if (!seenPaths.Add(path))
            {
                throw new CorpusError($"duplicate input path in corpus index: `{path}`");
            }
            if (inputs.Count > 0 && string.CompareOrdinal(inputs[^1].Path, path) >= 0)
            {
                throw new CorpusError(
                    $"inputs must be sorted by path in ordinal order; `{path}` is out of order");
            }

            var storedBlake3 = obj.TryGetPropertyValue("blake3", out var blakeNode) && blakeNode is not null
                ? GetString(obj, "blake3", "inputs[]")
                : "";
            if (!forUpdate && !IsHex64(storedBlake3))
            {
                throw new CorpusError($"input `{path}` has invalid or missing blake3 pin");
            }
            var fullPath = Path.Combine(root, path.Replace('/', Path.DirectorySeparatorChar));
            if (!File.Exists(fullPath))
            {
                throw new CorpusError($"missing corpus input file `{path}`");
            }
            var actualBlake3 = Blake3.HashHex(File.ReadAllBytes(fullPath));
            if (!forUpdate && storedBlake3 != actualBlake3)
            {
                throw new CorpusError(
                    $"input hash mismatch for `{path}`: expected {storedBlake3}, actual {actualBlake3}");
            }
            inputs.Add(new InputDef(kind, path, actualBlake3));
        }

        // Every file under tests/scientific-corpus/inputs must be indexed so
        // adding a scenario/genome cannot silently escape the pin review.
        var localInputsDir = Path.Combine(corpusRoot, InputsDir);
        if (Directory.Exists(localInputsDir))
        {
            foreach (var file in Directory.GetFiles(localInputsDir, "*", SearchOption.AllDirectories))
            {
                var rel = Path.GetRelativePath(root, file).Replace('\\', '/');
                if (!seenPaths.Contains(rel))
                {
                    throw new CorpusError(
                        $"unindexed corpus input file `{rel}`; add it to inputs[] with a pinned blake3");
                }
            }
        }
        return inputs;
    }

    private static List<CaseDef> ParseCases(
        JsonObject rootNode,
        EngineDef engine,
        List<InputDef> inputs,
        List<ulong> seeds,
        bool forUpdate)
    {
        _ = engine;
        var scenarioPaths = inputs.Where(i => i.Kind == "scenario").Select(i => i.Path)
            .ToHashSet(StringComparer.Ordinal);
        var genomePaths = inputs.Where(i => i.Kind == "genome").Select(i => i.Path)
            .ToHashSet(StringComparer.Ordinal);
        var seedSet = seeds.ToHashSet();
        var cases = new List<CaseDef>();
        var ids = new HashSet<string>(StringComparer.Ordinal);
        foreach (var item in AsArray(rootNode["cases"], "cases"))
        {
            var obj = AsObject(item, "cases[]");
            RequireOnlyKeys(
                obj,
                [
                    "id",
                    "description",
                    "scenario",
                    "genome",
                    "seed",
                    "ticks",
                    "hash_every",
                    "args",
                    "checkpoint",
                    "artifacts",
                ],
                "cases[]");
            var id = GetString(obj, "id", "cases[]");
            if (!Regex.IsMatch(id, "^[a-z0-9_]+$"))
            {
                throw new CorpusError($"case id `{id}` must match ^[a-z0-9_]+$");
            }
            if (!ids.Add(id))
            {
                throw new CorpusError($"duplicate case id `{id}`");
            }
            if (cases.Count > 0 && string.CompareOrdinal(cases[^1].Id, id) >= 0)
            {
                throw new CorpusError(
                    $"cases must be sorted by id in ordinal order; `{id}` is out of order");
            }
            var description = GetString(obj, "description", $"case {id}");
            if (string.IsNullOrWhiteSpace(description))
            {
                throw new CorpusError($"case `{id}` description must be non-empty");
            }
            var scenario = ValidateRepoRelativePath(
                GetString(obj, "scenario", $"case {id}"),
                $"case {id} scenario");
            if (!scenarioPaths.Contains(scenario))
            {
                throw new CorpusError(
                    $"unindexed scenario `{scenario}` in case `{id}`; add it to inputs[]");
            }
            var genome = ValidateRepoRelativePath(
                GetString(obj, "genome", $"case {id}"),
                $"case {id} genome");
            if (!genomePaths.Contains(genome))
            {
                throw new CorpusError(
                    $"unindexed genome `{genome}` in case `{id}`; add it to inputs[]");
            }
            var seed = GetUlong(obj, "seed", $"case {id}");
            if (!seedSet.Contains(seed))
            {
                throw new CorpusError(
                    $"unindexed seed {seed} in case `{id}`; add it to seeds[]");
            }
            var ticks = GetUlong(obj, "ticks", $"case {id}");
            if (ticks == 0)
            {
                throw new CorpusError($"case `{id}` ticks must be > 0");
            }
            if (ticks > 10_000)
            {
                throw new CorpusError(
                    $"case `{id}` ticks={ticks} exceeds the bounded corpus budget (max 10000)");
            }
            var hashEvery = GetInt(obj, "hash_every", $"case {id}");
            if (hashEvery <= 0)
            {
                throw new CorpusError($"case `{id}` hash_every must be > 0");
            }
            if (ticks % (ulong)hashEvery != 0)
            {
                throw new CorpusError(
                    $"case `{id}` ticks={ticks} must be divisible by hash_every={hashEvery}");
            }
            var extraArgs = ParseExtraArgs(obj, id);
            var checkpoint = ParseCheckpoint(obj, id, ticks);
            var artifacts = ParseArtifactRefs(obj, id, forUpdate);
            cases.Add(new CaseDef(
                id,
                description,
                scenario,
                genome,
                seed,
                ticks,
                hashEvery,
                extraArgs,
                checkpoint,
                artifacts));
        }
        return cases;
    }

    private static List<string> ParseExtraArgs(JsonObject obj, string caseId)
    {
        if (!obj.TryGetPropertyValue("args", out var argsNode) || argsNode is null)
        {
            return [];
        }
        var array = AsArray(argsNode, $"case {caseId} args");
        var args = new List<string>();
        foreach (var item in array)
        {
            if (item is null)
            {
                throw new CorpusError($"case `{caseId}` args entries must be strings");
            }
            args.Add(AsStringNode(item, $"case {caseId} args[]"));
        }
        ValidateExtraArgs(args, $"case {caseId}");
        return args;
    }

    private static void ValidateExtraArgs(IReadOnlyList<string> args, string context)
    {
        if (args.Count % 2 != 0)
        {
            throw new CorpusError($"{context} args must be --flag value pairs");
        }
        var seen = new HashSet<string>(StringComparer.Ordinal);
        for (var i = 0; i < args.Count; i += 2)
        {
            var flag = args[i];
            if (!AllowedExtraFlags.Contains(flag))
            {
                throw new CorpusError(
                    $"{context} args contains unsupported flag `{flag}`; allowed: " +
                    string.Join(", ", AllowedExtraFlags.OrderBy(x => x, StringComparer.Ordinal)));
            }
            if (seen.Contains(flag))
            {
                throw new CorpusError($"{context} args repeats flag `{flag}`");
            }
            seen.Add(flag);
            if (!ulong.TryParse(args[i + 1], NumberStyles.None, CultureInfo.InvariantCulture, out var value)
                || value == 0)
            {
                throw new CorpusError(
                    $"{context} args value for `{flag}` must be a positive integer");
            }
        }
    }

    private static CheckpointDef? ParseCheckpoint(JsonObject obj, string caseId, ulong ticks)
    {
        if (!obj.TryGetPropertyValue("checkpoint", out var node) || node is null)
        {
            return null;
        }
        var cp = AsObject(node, $"case {caseId} checkpoint");
        RequireOnlyKeys(cp, ["tick", "hash_every"], $"case {caseId} checkpoint");
        var tick = GetUlong(cp, "tick", $"case {caseId} checkpoint");
        var hashEvery = GetInt(cp, "hash_every", $"case {caseId} checkpoint");
        if (tick == 0 || tick >= ticks)
        {
            throw new CorpusError(
                $"case `{caseId}` checkpoint.tick must be in (0, ticks={ticks}), got {tick}");
        }
        if (hashEvery <= 0 || tick % (ulong)hashEvery != 0)
        {
            throw new CorpusError(
                $"case `{caseId}` checkpoint.tick={tick} must be divisible by checkpoint.hash_every={hashEvery} > 0");
        }
        if (ticks % (ulong)hashEvery != 0)
        {
            throw new CorpusError(
                $"case `{caseId}` ticks={ticks} must be divisible by checkpoint.hash_every={hashEvery}");
        }
        return new CheckpointDef(tick, hashEvery);
    }

    private static List<ArtifactRef> ParseArtifactRefs(JsonObject obj, string caseId, bool forUpdate)
    {
        if (!obj.TryGetPropertyValue("artifacts", out var node) || node is null)
        {
            return [];
        }
        var array = AsArray(node, $"case {caseId} artifacts");
        var artifacts = new List<ArtifactRef>();
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (var item in array)
        {
            var artifact = AsObject(item, $"case {caseId} artifacts[]");
            RequireOnlyKeys(artifact, ["path", "blake3", "size_bytes"], $"case {caseId} artifacts[]");
            var path = GetString(artifact, "path", $"case {caseId} artifacts[]");
            if (path.Contains('/') || path.Contains('\\') || path is "." or ".." || path.Length == 0)
            {
                throw new CorpusError(
                    $"case `{caseId}` artifact path `{path}` must be a simple file name");
            }
            if (!seen.Add(path))
            {
                throw new CorpusError($"case `{caseId}` has duplicate artifact `{path}`");
            }
            if (artifacts.Count > 0 && string.CompareOrdinal(artifacts[^1].Path, path) >= 0)
            {
                throw new CorpusError(
                    $"case `{caseId}` artifacts must be sorted by path in ordinal order");
            }
            var blake3 = artifact.TryGetPropertyValue("blake3", out var blakeNode) && blakeNode is not null
                ? GetString(artifact, "blake3", $"case {caseId} artifacts[]")
                : "";
            var size = artifact.TryGetPropertyValue("size_bytes", out var sizeNode) && sizeNode is not null
                ? GetLong(artifact, "size_bytes", $"case {caseId} artifacts[]")
                : 0;
            if (!forUpdate && !IsHex64(blake3))
            {
                throw new CorpusError(
                    $"case `{caseId}` artifact `{path}` has invalid or missing blake3 pin");
            }
            if (!forUpdate && size < 0)
            {
                throw new CorpusError(
                    $"case `{caseId}` artifact `{path}` has invalid size_bytes {size}");
            }
            artifacts.Add(new ArtifactRef(path, blake3, size));
        }
        return artifacts;
    }

    private static List<string> ExpectedArtifactNames(CaseDef caseDef)
    {
        var names = new List<string>
        {
            "lineage_digest.json",
            "metrics.json",
            "replay_hash_digest.json",
            "run_manifest.json",
            "summary.json",
        };
        if (caseDef.Checkpoint is not null)
        {
            names.Add("checkpoint_roundtrip.json");
        }
        names.Sort(StringComparer.Ordinal);
        return names;
    }

    // ---------------------------------------------------------------------
    // Golden index and BLAKE3 artifact index validation
    // ---------------------------------------------------------------------

    private static void ValidateGoldenIndex(string root, string corpusRoot, CorpusDef corpus)
    {
        var hashesPath = Path.Combine(corpusRoot, HashesFile);
        if (!File.Exists(hashesPath))
        {
            throw new CorpusError($"missing artifact hash index `{CorpusDir}/{HashesFile}`");
        }
        var hashesBytes = File.ReadAllBytes(hashesPath);
        string text;
        try
        {
            text = new UTF8Encoding(false, true).GetString(hashesBytes);
        }
        catch (DecoderFallbackException error)
        {
            throw new CorpusError($"artifact hash index is not valid UTF-8: {error.Message}");
        }
        if (text.Contains('\r', StringComparison.Ordinal))
        {
            throw new CorpusError("artifact hash index must use LF newlines only");
        }
        if (text.Length > 0 && !text.EndsWith('\n'))
        {
            throw new CorpusError("artifact hash index must end with a newline");
        }

        var hashEntries = new Dictionary<string, string>(StringComparer.Ordinal);
        string? previousPath = null;
        var lineNumber = 0;
        foreach (var rawLine in text.Split('\n'))
        {
            lineNumber++;
            if (rawLine.Length == 0 && lineNumber == text.Split('\n').Length)
            {
                continue;
            }
            var match = Regex.Match(rawLine, "^([0-9a-f]{64})  (.+)$");
            if (!match.Success)
            {
                throw new CorpusError(
                    $"malformed {HashesFile} line {lineNumber}: expected `<blake3>  <relative_path>`");
            }
            var hash = match.Groups[1].Value;
            var relPath = match.Groups[2].Value;
            if (relPath.Contains('\\') || relPath.StartsWith('/') || relPath.Split('/').Contains(".."))
            {
                throw new CorpusError(
                    $"invalid artifact path `{relPath}` in {HashesFile} line {lineNumber}");
            }
            if (!relPath.StartsWith($"{GoldensDir}/", StringComparison.Ordinal))
            {
                throw new CorpusError(
                    $"artifact path `{relPath}` in {HashesFile} must start with `{GoldensDir}/`");
            }
            if (previousPath is not null && string.CompareOrdinal(previousPath, relPath) >= 0)
            {
                throw new CorpusError(
                    $"{HashesFile} must be sorted by artifact path with unique entries; `{relPath}` is out of order");
            }
            previousPath = relPath;
            if (!hashEntries.TryAdd(relPath, hash))
            {
                throw new CorpusError($"duplicate artifact path `{relPath}` in {HashesFile}");
            }
            var fullPath = Path.Combine(corpusRoot, relPath.Replace('/', Path.DirectorySeparatorChar));
            if (!File.Exists(fullPath))
            {
                throw new CorpusError(
                    $"missing golden artifact `{relPath}` listed in {HashesFile}");
            }
            var actualHash = Blake3.HashHex(File.ReadAllBytes(fullPath));
            if (actualHash != hash)
            {
                throw new CorpusError(
                    $"artifact hash mismatch for `{relPath}`: index {hash}, actual {actualHash}");
            }
        }

        var expectedRelPaths = new HashSet<string>(StringComparer.Ordinal);
        var goldensPath = Path.Combine(corpusRoot, GoldensDir);
        foreach (var caseDef in corpus.Cases)
        {
            var expectedNames = ExpectedArtifactNames(caseDef);
            var actualNames = caseDef.Artifacts.Select(a => a.Path).OrderBy(x => x, StringComparer.Ordinal).ToList();
            if (!actualNames.SequenceEqual(expectedNames, StringComparer.Ordinal))
            {
                throw new CorpusError(
                    $"case `{caseDef.Id}` artifacts in corpus.json are " +
                    $"[{string.Join(", ", actualNames)}], expected [{string.Join(", ", expectedNames)}]");
            }
            foreach (var artifact in caseDef.Artifacts)
            {
                var relPath = $"{GoldensDir}/{caseDef.Id}/{artifact.Path}";
                expectedRelPaths.Add(relPath);
                if (!hashEntries.TryGetValue(relPath, out var indexedHash))
                {
                    throw new CorpusError(
                        $"golden artifact `{relPath}` from case `{caseDef.Id}` is missing from {HashesFile}");
                }
                var fullPath = Path.Combine(corpusRoot, relPath.Replace('/', Path.DirectorySeparatorChar));
                if (!File.Exists(fullPath))
                {
                    throw new CorpusError($"missing golden artifact `{relPath}`");
                }
                var bytes = File.ReadAllBytes(fullPath);
                var actualHash = Blake3.HashHex(bytes);
                if (artifact.Blake3 != actualHash || indexedHash != actualHash)
                {
                    throw new CorpusError(
                        $"artifact hash mismatch for `{relPath}`: corpus.json {artifact.Blake3}, " +
                        $"{HashesFile} {indexedHash}, actual {actualHash}");
                }
                if (artifact.SizeBytes != bytes.Length)
                {
                    throw new CorpusError(
                        $"artifact size mismatch for `{relPath}`: index {artifact.SizeBytes}, actual {bytes.Length}");
                }
            }
        }

        if (Directory.Exists(goldensPath))
        {
            foreach (var file in Directory.GetFiles(goldensPath, "*", SearchOption.AllDirectories))
            {
                var rel = Path.GetRelativePath(corpusRoot, file).Replace('\\', '/');
                if (!expectedRelPaths.Contains(rel))
                {
                    throw new CorpusError($"unindexed golden artifact file `{rel}`");
                }
            }
        }
        else
        {
            throw new CorpusError($"missing goldens directory `{CorpusDir}/{GoldensDir}`");
        }
    }

    private static (byte[] CorpusBytes, byte[] HashesBytes) BuildIndexFiles(
        CorpusDef corpus,
        Dictionary<string, Dictionary<string, byte[]>> generatedByCase)
    {
        var corpusNode = new JsonObject
        {
            ["schema"] = CorpusSchema,
            ["schema_version"] = CorpusSchemaVersion,
            ["description"] = corpus.Description,
            ["engine"] = new JsonObject
            {
                ["name"] = corpus.Engine.Name,
                ["version"] = corpus.Engine.Version,
                ["isa_version"] = corpus.Engine.IsaVersion,
                ["genome_format_version"] = corpus.Engine.GenomeFormatVersion,
                ["protocol_schema_version"] = corpus.Engine.ProtocolSchemaVersion,
                ["run_manifest_schema"] = corpus.Engine.RunManifestSchema,
                ["run_manifest_schema_version"] = corpus.Engine.RunManifestSchemaVersion,
                ["metrics_schema"] = corpus.Engine.MetricsSchema,
                ["metrics_schema_version"] = corpus.Engine.MetricsSchemaVersion,
                ["replay_schema"] = corpus.Engine.ReplaySchema,
                ["replay_schema_version"] = corpus.Engine.ReplaySchemaVersion,
                ["hash_checks_schema"] = corpus.Engine.HashChecksSchema,
                ["hash_checks_schema_version"] = corpus.Engine.HashChecksSchemaVersion,
                ["state_hash_algorithm"] = corpus.Engine.StateHashAlgorithm,
            },
            ["seeds"] = new JsonArray(corpus.Seeds.Select(s => (JsonNode?)JsonValue.Create(s)).ToArray()),
            ["inputs"] = new JsonArray(
                corpus.Inputs.OrderBy(i => i.Path, StringComparer.Ordinal)
                    .Select(i => (JsonNode?)new JsonObject
                    {
                        ["kind"] = i.Kind,
                        ["path"] = i.Path,
                        ["blake3"] = i.Blake3,
                    })
                    .ToArray()),
            ["cases"] = new JsonArray(
                corpus.Cases.OrderBy(c => c.Id, StringComparer.Ordinal)
                    .Select(c => (JsonNode?)BuildCaseIndexNode(c, generatedByCase[c.Id]))
                    .ToArray()),
        };

        var hashesLines = new List<(string Path, string Hash)>();
        foreach (var caseDef in corpus.Cases.OrderBy(c => c.Id, StringComparer.Ordinal))
        {
            foreach (var artifactName in ExpectedArtifactNames(caseDef))
            {
                var bytes = generatedByCase[caseDef.Id][artifactName];
                var rel = $"{GoldensDir}/{caseDef.Id}/{artifactName}";
                hashesLines.Add((rel, Blake3.HashHex(bytes)));
            }
        }
        hashesLines.Sort((a, b) => string.CompareOrdinal(a.Path, b.Path));
        var hashesText = string.Concat(hashesLines.Select(entry => $"{entry.Hash}  {entry.Path}\n"));
        return (
            CanonicalJsonBytes(corpusNode),
            new UTF8Encoding(false).GetBytes(hashesText));
    }

    private static JsonObject BuildCaseIndexNode(CaseDef caseDef, Dictionary<string, byte[]> artifacts)
    {
        var node = new JsonObject
        {
            ["id"] = caseDef.Id,
            ["description"] = caseDef.Description,
            ["scenario"] = caseDef.Scenario,
            ["genome"] = caseDef.Genome,
            ["seed"] = JsonValue.Create(caseDef.Seed),
            ["ticks"] = JsonValue.Create(caseDef.Ticks),
            ["hash_every"] = caseDef.HashEvery,
            ["args"] = new JsonArray(caseDef.Args.Select(a => (JsonNode?)JsonValue.Create(a)).ToArray()),
        };
        if (caseDef.Checkpoint is not null)
        {
            node["checkpoint"] = new JsonObject
            {
                ["tick"] = JsonValue.Create(caseDef.Checkpoint.Tick),
                ["hash_every"] = caseDef.Checkpoint.HashEvery,
            };
        }
        node["artifacts"] = new JsonArray(
            artifacts.Keys.OrderBy(x => x, StringComparer.Ordinal)
                .Select(name =>
                {
                    var bytes = artifacts[name];
                    return (JsonNode?)new JsonObject
                    {
                        ["path"] = name,
                        ["blake3"] = Blake3.HashHex(bytes),
                        ["size_bytes"] = bytes.Length,
                    };
                })
                .ToArray());
        return node;
    }

    // ---------------------------------------------------------------------
    // Running one case and building canonical artifacts
    // ---------------------------------------------------------------------

    private static (Dictionary<string, byte[]> Artifacts, long ElapsedMs) GenerateCase(
        string root,
        string binary,
        EngineDef engine,
        CaseDef caseDef,
        string workDir)
    {
        var caseDir = Path.Combine(workDir, caseDef.Id);
        Directory.CreateDirectory(caseDir);
        var started = Stopwatch.StartNew();

        var primary = RunPrimaryResult(root, binary, engine, caseDir, caseDef);
        var artifacts = new Dictionary<string, byte[]>(StringComparer.Ordinal)
        {
            ["run_manifest.json"] = primary.ManifestBytes,
            ["metrics.json"] = primary.MetricsBytes,
            ["summary.json"] = BuildSummary(caseDef, primary),
            ["lineage_digest.json"] = BuildLineageDigest(caseDef, primary),
            ["replay_hash_digest.json"] = BuildReplayHashDigest(caseDef, primary),
        };
        if (caseDef.Checkpoint is not null)
        {
            artifacts["checkpoint_roundtrip.json"] =
                BuildCheckpointRoundtrip(root, binary, engine, caseDir, caseDef, primary);
        }
        started.Stop();
        return (artifacts, started.ElapsedMilliseconds);
    }

    private static SimulationOutputs RunPrimaryResult(
        string root,
        string binary,
        EngineDef engine,
        string caseDir,
        CaseDef caseDef)
    {
        return RunSimulationResult(
            root,
            binary,
            engine,
            caseDir,
            caseDef,
            caseDef.Ticks,
            caseDef.HashEvery);
    }

    private static SimulationOutputs RunSimulationResult(
        string root,
        string binary,
        EngineDef engine,
        string caseDir,
        CaseDef caseDef,
        ulong ticks,
        int hashEvery)
    {
        var rawManifestPath = Path.Combine(caseDir, "raw_manifest.json");
        var metricsPath = Path.Combine(caseDir, "raw_metrics.json");
        var replayPath = Path.Combine(caseDir, "raw_replay.jsonl");
        var hashChecksPath = Path.Combine(caseDir, "raw_hash_checks.json");
        var rawArtifactsPath = Path.Combine(caseDir, "raw_artifacts.json");

        var args = BuildSimulationArgs(
            caseDef,
            ticks,
            hashEvery,
            rawManifestPath,
            metricsPath,
            replayPath,
            hashChecksPath,
            rawArtifactsPath);
        RunHeadlessExpectOk(binary, root, args, $"case `{caseDef.Id}` simulation (ticks={ticks})");

        var rawManifestBytes = File.ReadAllBytes(rawManifestPath);
        var metricsBytes = File.ReadAllBytes(metricsPath);
        var replayBytes = File.ReadAllBytes(replayPath);
        var hashChecksBytes = File.ReadAllBytes(hashChecksPath);
        CrossCheckRawArtifacts(rawArtifactsPath, new Dictionary<string, string>
        {
            ["manifest"] = rawManifestPath,
            ["metrics"] = metricsPath,
            ["replay"] = replayPath,
            ["hash_checks"] = hashChecksPath,
        }, caseDef.Id);

        var manifest = NormalizeAndValidateManifest(
            rawManifestBytes,
            engine,
            caseDef,
            ticks);
        var stateHash = GetString(manifest, "state_hash", $"case {caseDef.Id} manifest");
        var metrics = ValidateMetrics(
            metricsBytes,
            engine,
            caseDef.Id,
            ticks,
            stateHash,
            manifest);
        var (replayHeader, replayRecords) = ValidateReplay(
            replayBytes,
            engine,
            caseDef.Id,
            manifest);
        var (hashChecks, hashEntries) = ValidateHashChecks(
            hashChecksBytes,
            engine,
            caseDef.Id,
            hashEvery,
            ticks,
            stateHash);
        var manifestBytes = CanonicalJsonBytes(manifest);
        return new SimulationOutputs(
            manifest,
            manifestBytes,
            stateHash,
            metricsBytes,
            metrics,
            replayBytes,
            replayHeader,
            replayRecords,
            hashChecksBytes,
            hashChecks,
            hashEntries,
            rawManifestPath,
            hashChecksPath);
    }

    private static List<string> BuildSimulationArgs(
        CaseDef caseDef,
        ulong ticks,
        int hashEvery,
        string manifestPath,
        string metricsPath,
        string replayPath,
        string hashChecksPath,
        string artifactsPath)
    {
        var args = new List<string>
        {
            "--scenario",
            caseDef.Scenario,
            "--genome",
            caseDef.Genome,
            "--seed",
            caseDef.Seed.ToString(CultureInfo.InvariantCulture),
            "--ticks",
            ticks.ToString(CultureInfo.InvariantCulture),
            "--summary-every",
            "0",
            "--no-timing",
            "--export-profile", "legacy-v11",
        };
        args.AddRange(caseDef.Args);
        args.AddRange(
        [
            "--report-json",
            manifestPath,
            "--metrics-out",
            metricsPath,
            "--replay-out",
            replayPath,
            "--hash-checks",
            hashChecksPath,
            "--hash-every",
            hashEvery.ToString(CultureInfo.InvariantCulture),
            "--artifacts-out",
            artifactsPath,
        ]);
        return args;
    }

    private static void CrossCheckRawArtifacts(
        string artifactsReportPath,
        Dictionary<string, string> expectedFiles,
        string caseId)
    {
        if (!File.Exists(artifactsReportPath))
        {
            throw new CorpusError(
                $"case `{caseId}` headless did not write raw artifacts report `{artifactsReportPath}`");
        }
        JsonObject report;
        try
        {
            report = AsObject(JsonNode.Parse(File.ReadAllText(artifactsReportPath)), "raw artifacts");
        }
        catch (JsonException error)
        {
            throw new CorpusError($"case `{caseId}` raw artifacts report is invalid JSON: {error.Message}");
        }
        foreach (var (key, filePath) in expectedFiles)
        {
            var entry = AsObject(report[key], $"raw artifacts.{key}");
            var declaredHash = GetString(entry, "blake3", $"raw artifacts.{key}");
            var declaredSize = GetLong(entry, "size_bytes", $"raw artifacts.{key}");
            var bytes = File.ReadAllBytes(filePath);
            var actualHash = Blake3.HashHex(bytes);
            if (declaredHash != actualHash || declaredSize != bytes.Length)
            {
                throw new CorpusError(
                    $"internal BLAKE3 self-check failed for case `{caseId}` file `{Path.GetFileName(filePath)}`: " +
                    $"headless artifacts report blake3={declaredHash} size={declaredSize}, " +
                    $"script blake3={actualHash} size={bytes.Length}");
            }
            var recordedPath = GetString(entry, "path", $"raw artifacts.{key}");
            if (recordedPath != Path.GetFileName(filePath))
            {
                throw new CorpusError(
                    $"case `{caseId}` raw artifacts report recorded unexpected path `{recordedPath}` for `{key}`");
            }
        }
    }

    private static JsonObject NormalizeAndValidateManifest(
        byte[] rawManifestBytes,
        EngineDef expectedEngine,
        CaseDef caseDef,
        ulong expectedTicks)
    {
        JsonObject manifest;
        try
        {
            manifest = AsObject(JsonNode.Parse(rawManifestBytes), $"case {caseDef.Id} manifest");
        }
        catch (JsonException error)
        {
            throw new CorpusError($"case `{caseDef.Id}` manifest is invalid JSON: {error.Message}");
        }
        var manifestSchema = GetString(manifest, "schema", $"case {caseDef.Id} manifest");
        var manifestSchemaVersion = GetInt(manifest, "schema_version", $"case {caseDef.Id} manifest");
        if (manifestSchema != expectedEngine.RunManifestSchema ||
            manifestSchemaVersion != expectedEngine.RunManifestSchemaVersion)
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` manifest schema/version `{manifestSchema}` v{manifestSchemaVersion} " +
                $"does not match corpus index");
        }
        if (manifest.ContainsKey("runtime"))
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` manifest contains a runtime/timing block despite --no-timing; " +
                "refusing to mask timing data");
        }

        var engine = AsObject(manifest["engine"], $"case {caseDef.Id} manifest.engine");
        if (GetString(engine, "name", "manifest.engine") != expectedEngine.Name ||
            GetString(engine, "version", "manifest.engine") != expectedEngine.Version ||
            GetInt(engine, "isa_version", "manifest.engine") != expectedEngine.IsaVersion ||
            GetInt(engine, "genome_format_version", "manifest.engine") != expectedEngine.GenomeFormatVersion ||
            GetInt(engine, "protocol_schema_version", "manifest.engine") != expectedEngine.ProtocolSchemaVersion ||
            GetString(engine, "state_hash_algorithm", "manifest.engine") != expectedEngine.StateHashAlgorithm)
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` manifest engine does not match corpus index versions " +
                $"({expectedEngine.Name} {expectedEngine.Version}, ISA {expectedEngine.IsaVersion})");
        }

        if (GetUlong(manifest, "seed", $"case {caseDef.Id} manifest") != caseDef.Seed)
        {
            throw new CorpusError($"case `{caseDef.Id}` manifest seed mismatch");
        }
        if (GetUlong(manifest, "ticks", $"case {caseDef.Id} manifest") != expectedTicks)
        {
            throw new CorpusError($"case `{caseDef.Id}` manifest ticks mismatch");
        }

        var scenario = AsObject(manifest["scenario"], $"case {caseDef.Id} manifest.scenario");
        var rawScenarioPath = GetString(scenario, "path", $"case {caseDef.Id} manifest.scenario");
        var scenarioPath = NormalizeRepoRelativePath(rawScenarioPath);
        scenario["path"] = scenarioPath;
        if (scenarioPath != caseDef.Scenario)
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` manifest scenario path `{scenarioPath}` != indexed `{caseDef.Scenario}`");
        }

        var genomes = AsArray(manifest["genomes"], $"case {caseDef.Id} manifest.genomes");
        if (genomes.Count != 1)
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` manifest must reference exactly one genome, got {genomes.Count}");
        }
        var genome = AsObject(genomes[0], $"case {caseDef.Id} manifest.genomes[0]");
        var rawGenomePath = GetString(genome, "path", $"case {caseDef.Id} manifest.genomes[0]");
        var genomePath = NormalizeRepoRelativePath(rawGenomePath);
        genome["path"] = genomePath;
        if (genomePath != caseDef.Genome)
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` manifest genome path `{genomePath}` != indexed `{caseDef.Genome}`");
        }

        var stateHash = GetString(manifest, "state_hash", $"case {caseDef.Id} manifest");
        if (!IsHex64(stateHash))
        {
            throw new CorpusError($"case `{caseDef.Id}` manifest state_hash is not 64 lowercase hex");
        }
        var genesisDigest = GetString(manifest, "genesis_digest", $"case {caseDef.Id} manifest");
        if (!IsHex64(genesisDigest))
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` manifest genesis_digest is not 64 lowercase hex");
        }
        var finalSummary = AsObject(manifest["final_summary"], $"case {caseDef.Id} manifest.final_summary");
        if (GetUlong(finalSummary, "tick", "manifest.final_summary") != expectedTicks)
        {
            throw new CorpusError($"case `{caseDef.Id}` final_summary.tick mismatch");
        }
        return manifest;
    }

    private static JsonObject ValidateMetrics(
        byte[] metricsBytes,
        EngineDef expectedEngine,
        string caseId,
        ulong expectedTicks,
        string stateHash,
        JsonObject manifest)
    {
        JsonObject metrics;
        try
        {
            metrics = AsObject(JsonNode.Parse(metricsBytes), $"case {caseId} metrics");
        }
        catch (JsonException error)
        {
            throw new CorpusError($"case `{caseId}` metrics is invalid JSON: {error.Message}");
        }
        if (GetString(metrics, "schema", $"case {caseId} metrics") != expectedEngine.MetricsSchema)
        {
            throw new CorpusError($"case `{caseId}` metrics has unexpected schema");
        }
        if (GetInt(metrics, "schema_version", $"case {caseId} metrics") != expectedEngine.MetricsSchemaVersion)
        {
            throw new CorpusError($"case `{caseId}` metrics has unsupported schema_version");
        }
        var engine = AsObject(metrics["engine"], $"case {caseId} metrics.engine");
        if (GetUlong(engine, "seed", "metrics.engine") != GetUlong(manifest, "seed", "manifest") ||
            GetUlong(engine, "ticks", "metrics.engine") != expectedTicks ||
            GetString(engine, "state_hash", "metrics.engine") != stateHash)
        {
            throw new CorpusError($"case `{caseId}` metrics engine does not match manifest");
        }
        var samples = AsArray(metrics["samples"], $"case {caseId} metrics.samples");
        if (samples.Count == 0)
        {
            throw new CorpusError($"case `{caseId}` metrics.samples must not be empty");
        }
        ulong previousTick = 0;
        foreach (var sampleNode in samples)
        {
            var sample = AsObject(sampleNode, $"case {caseId} metrics.samples[]");
            var tick = GetUlong(sample, "tick", $"case {caseId} metrics.samples[].tick");
            if (tick <= previousTick || tick > expectedTicks)
            {
                throw new CorpusError(
                    $"case `{caseId}` metrics sample ticks must increase and stay <= {expectedTicks}");
            }
            previousTick = tick;
        }
        return metrics;
    }

    private static (JsonObject Header, List<JsonObject> Records) ValidateReplay(
        byte[] replayBytes,
        EngineDef expectedEngine,
        string caseId,
        JsonObject manifest)
    {
        string text;
        try
        {
            text = new UTF8Encoding(false, true).GetString(replayBytes);
        }
        catch (DecoderFallbackException error)
        {
            throw new CorpusError($"case `{caseId}` replay JSONL is not valid UTF-8: {error.Message}");
        }
        if (text.Length == 0 || !text.EndsWith('\n'))
        {
            throw new CorpusError($"case `{caseId}` replay JSONL must end with a newline");
        }
        var lines = text.Split('\n');
        if (lines.Length < 2)
        {
            throw new CorpusError($"case `{caseId}` replay JSONL must contain a header line");
        }
        var records = new List<JsonObject>();
        JsonObject? header = null;
        for (var i = 0; i < lines.Length - 1; i++)
        {
            JsonObject lineObj;
            try
            {
                lineObj = AsObject(JsonNode.Parse(lines[i]), $"case {caseId} replay line {i + 1}");
            }
            catch (JsonException error)
            {
                throw new CorpusError(
                    $"case `{caseId}` replay JSONL line {i + 1} is invalid JSON: {error.Message}");
            }
            if (i == 0)
            {
                header = lineObj;
                if (GetString(header, "type", "replay header") != "header" ||
                    GetString(header, "schema", "replay header") != expectedEngine.ReplaySchema ||
                    GetInt(header, "schema_version", "replay header") != expectedEngine.ReplaySchemaVersion)
                {
                    throw new CorpusError($"case `{caseId}` replay header schema/type is invalid");
                }
            }
            else
            {
                if (GetString(lineObj, "type", "replay record") != "record")
                {
                    throw new CorpusError($"case `{caseId}` replay line {i + 1} is not a record");
                }
                records.Add(lineObj);
            }
        }
        var replayInfo = AsObject(manifest["replay"], $"case {caseId} manifest.replay");
        var expectedRecords = GetUlong(replayInfo, "total_records", "manifest.replay");
        if ((ulong)records.Count != expectedRecords)
        {
            throw new CorpusError(
                $"case `{caseId}` replay JSONL has {records.Count} records, manifest declares {expectedRecords}");
        }
        return (header!, records);
    }

    private static (JsonObject Node, List<HashCheckEntry> Entries) ValidateHashChecks(
        byte[] hashChecksBytes,
        EngineDef expectedEngine,
        string caseId,
        int hashEvery,
        ulong expectedTicks,
        string stateHash)
    {
        JsonObject node;
        try
        {
            node = AsObject(JsonNode.Parse(hashChecksBytes), $"case {caseId} hash-checks");
        }
        catch (JsonException error)
        {
            throw new CorpusError($"case `{caseId}` hash-checks is invalid JSON: {error.Message}");
        }
        if (GetString(node, "schema", $"case {caseId} hash-checks") != expectedEngine.HashChecksSchema)
        {
            throw new CorpusError($"case `{caseId}` hash-checks has unexpected schema");
        }
        if (GetInt(node, "schema_version", $"case {caseId} hash-checks") != expectedEngine.HashChecksSchemaVersion)
        {
            throw new CorpusError($"case `{caseId}` hash-checks has unsupported schema_version");
        }
        if (GetInt(node, "interval_ticks", $"case {caseId} hash-checks") != hashEvery)
        {
            throw new CorpusError($"case `{caseId}` hash-checks interval_ticks mismatch");
        }
        var entries = new List<HashCheckEntry>();
        ulong previousTick = 0;
        foreach (var item in AsArray(node["checks"], $"case {caseId} hash-checks.checks"))
        {
            var check = AsObject(item, $"case {caseId} hash-checks.checks[]");
            var tick = GetUlong(check, "tick", "hash-checks.checks[].tick");
            var hash = GetString(check, "hash", "hash-checks.checks[].hash");
            if (!IsHex64(hash))
            {
                throw new CorpusError($"case `{caseId}` hash-checks hash at tick {tick} is invalid");
            }
            if (tick <= previousTick || tick > expectedTicks || tick % (ulong)hashEvery != 0)
            {
                throw new CorpusError(
                    $"case `{caseId}` hash-checks tick {tick} is out of order or off cadence");
            }
            previousTick = tick;
            entries.Add(new HashCheckEntry(tick, hash));
        }
        if (entries.Count == 0 || entries[^1].Tick != expectedTicks)
        {
            throw new CorpusError(
                $"case `{caseId}` hash-checks must include final tick {expectedTicks}");
        }
        if (entries[^1].Hash != stateHash)
        {
            throw new CorpusError(
                $"case `{caseId}` final hash-check does not match manifest state_hash");
        }
        return (node, entries);
    }

    private static byte[] BuildSummary(CaseDef caseDef, SimulationOutputs outputs)
    {
        var manifest = outputs.Manifest;
        var counters = AsObject(manifest["counters"], $"case {caseDef.Id} manifest.counters");
        var selectedCounters = new JsonObject();
        foreach (var field in SummaryCounterFields)
        {
            if (!counters.TryGetPropertyValue(field, out var value) || value is null)
            {
                throw new CorpusError(
                    $"case `{caseDef.Id}` manifest.counters missing field `{field}`");
            }
            selectedCounters[field] = value.DeepClone();
        }
        var samples = AsArray(outputs.Metrics["samples"], $"case {caseDef.Id} metrics.samples");
        var lastSample = AsObject(samples[^1], $"case {caseDef.Id} metrics.samples[last]");
        var summary = new JsonObject
        {
            ["schema"] = "vitagene.scientific-corpus.case-summary",
            ["schema_version"] = 1,
            ["case"] = caseDef.Id,
            ["scenario"] = caseDef.Scenario,
            ["genome"] = caseDef.Genome,
            ["seed"] = JsonValue.Create(caseDef.Seed),
            ["ticks"] = JsonValue.Create(caseDef.Ticks),
            ["hash_every"] = caseDef.HashEvery,
            ["state_hash"] = outputs.StateHash,
            ["genesis_digest"] = GetString(
                manifest,
                "genesis_digest",
                $"case {caseDef.Id} manifest"),
            ["final_summary"] = manifest["final_summary"]?.DeepClone(),
            ["audit"] = manifest["audit"]?.DeepClone(),
            ["counters"] = selectedCounters,
            ["replay"] = manifest["replay"]?.DeepClone(),
            ["metrics"] = new JsonObject
            {
                ["sample_interval_ticks"] = outputs.Metrics["sample_interval_ticks"]?.DeepClone(),
                ["sample_count"] = samples.Count,
                ["last_tick"] = lastSample["tick"]?.DeepClone(),
                ["last_cell_count"] = lastSample["cell_count"]?.DeepClone(),
                ["unavailable_metric_count"] =
                    AsArray(outputs.Metrics["unavailable_metrics"], "metrics.unavailable_metrics").Count,
            },
            ["hash_checks"] = new JsonObject
            {
                ["interval_ticks"] = caseDef.HashEvery,
                ["count"] = outputs.HashCheckEntries.Count,
                ["last_tick"] = JsonValue.Create(outputs.HashCheckEntries[^1].Tick),
                ["last_hash"] = outputs.HashCheckEntries[^1].Hash,
            },
        };
        return CanonicalJsonBytes(summary);
    }

    private static byte[] BuildLineageDigest(CaseDef caseDef, SimulationOutputs outputs)
    {
        var manifest = outputs.Manifest;
        var finalSummary = AsObject(manifest["final_summary"], $"case {caseDef.Id} final_summary");
        var counters = AsObject(manifest["counters"], $"case {caseDef.Id} counters");
        var lineage = new JsonObject
        {
            ["lineage_nodes"] = finalSummary["lineage_nodes"]?.DeepClone(),
            ["genomes"] = finalSummary["genomes"]?.DeepClone(),
            ["births"] = finalSummary["births"]?.DeepClone(),
            ["deaths"] = finalSummary["deaths"]?.DeepClone(),
            ["last_birth_tick"] = finalSummary["last_birth_tick"]?.DeepClone(),
            ["max_birth_depth"] = finalSummary["max_birth_depth"]?.DeepClone(),
            ["median_birth_depth_raw"] = finalSummary["median_birth_depth_raw"]?.DeepClone(),
            ["mutation_events"] = counters["mutation_events"]?.DeepClone(),
            ["replication_starts"] = counters["replication_starts"]?.DeepClone(),
            ["division_attempts"] = counters["division_attempts"]?.DeepClone(),
        };
        var lineagePayload = new JsonObject
        {
            ["genomes"] = manifest["genomes"]?.DeepClone(),
            ["lineage"] = lineage.DeepClone(),
        };
        var lineageDigest = Blake3.HashHex(CanonicalJsonBytes(lineagePayload));
        var milestoneBuilder = new StringBuilder();
        foreach (var entry in outputs.HashCheckEntries)
        {
            milestoneBuilder.Append(entry.Tick.ToString(CultureInfo.InvariantCulture));
            milestoneBuilder.Append(':');
            milestoneBuilder.Append(entry.Hash);
            milestoneBuilder.Append('\n');
        }
        var milestoneDigest = Blake3.HashHex(Encoding.UTF8.GetBytes(milestoneBuilder.ToString()));
        var node = new JsonObject
        {
            ["schema"] = "vitagene.scientific-corpus.lineage-digest",
            ["schema_version"] = 1,
            ["case"] = caseDef.Id,
            ["seed"] = JsonValue.Create(caseDef.Seed),
            ["ticks"] = JsonValue.Create(caseDef.Ticks),
            ["state_hash"] = outputs.StateHash,
            ["genesis_digest"] = GetString(
                manifest,
                "genesis_digest",
                $"case {caseDef.Id} manifest"),
            ["genomes"] = manifest["genomes"]?.DeepClone(),
            ["lineage"] = lineage,
            ["lineage_digest"] = lineageDigest,
            ["milestone_count"] = outputs.HashCheckEntries.Count,
            ["milestone_ticks"] = new JsonArray(
                outputs.HashCheckEntries.Select(e => (JsonNode?)JsonValue.Create(e.Tick)).ToArray()),
            ["milestone_digest"] = milestoneDigest,
        };
        return CanonicalJsonBytes(node);
    }

    private static byte[] BuildReplayHashDigest(CaseDef caseDef, SimulationOutputs outputs)
    {
        var replayInfo = AsObject(outputs.Manifest["replay"], $"case {caseDef.Id} manifest.replay");
        var rewrite = new JsonObject
        {
            ["schema"] = "vitagene.scientific-corpus.replay-hash-digest",
            ["schema_version"] = 1,
            ["case"] = caseDef.Id,
            ["seed"] = JsonValue.Create(caseDef.Seed),
            ["ticks"] = JsonValue.Create(caseDef.Ticks),
            ["replay"] = new JsonObject
            {
                ["blake3"] = Blake3.HashHex(outputs.ReplayBytes),
                ["size_bytes"] = outputs.ReplayBytes.Length,
                ["total_records"] = replayInfo["total_records"]?.DeepClone(),
                ["sealed_segments"] = replayInfo["sealed_segments"]?.DeepClone(),
                ["cursor"] = replayInfo["cursor"]?.DeepClone(),
                ["next_seq"] = replayInfo["next_seq"]?.DeepClone(),
                ["first_tick"] = replayInfo["first_tick"]?.DeepClone(),
                ["last_tick"] = replayInfo["last_tick"]?.DeepClone(),
            },
            ["hash_checks"] = new JsonObject
            {
                ["blake3"] = Blake3.HashHex(outputs.HashChecksBytes),
                ["size_bytes"] = outputs.HashChecksBytes.Length,
                ["interval_ticks"] = caseDef.HashEvery,
                ["count"] = outputs.HashCheckEntries.Count,
                ["ticks"] = new JsonArray(
                    outputs.HashCheckEntries.Select(e => (JsonNode?)JsonValue.Create(e.Tick)).ToArray()),
                ["last_tick"] = JsonValue.Create(outputs.HashCheckEntries[^1].Tick),
                ["last_hash"] = outputs.HashCheckEntries[^1].Hash,
                ["matches_manifest_state_hash"] = true,
            },
        };
        return CanonicalJsonBytes(rewrite);
    }

    private static byte[] BuildCheckpointRoundtrip(
        string root,
        string binary,
        EngineDef engine,
        string caseDir,
        CaseDef caseDef,
        SimulationOutputs primary)
    {
        var checkpoint = caseDef.Checkpoint
            ?? throw new CorpusError($"internal error: case `{caseDef.Id}` has no checkpoint spec");
        var checkpointDir = Path.Combine(caseDir, "checkpoint_segment");
        Directory.CreateDirectory(checkpointDir);
        var checkpointRepo = Path.Combine(checkpointDir, "checkpoint_repo");
        var cpManifestPath = Path.Combine(checkpointDir, "manifest.json");
        var cpMetricsPath = Path.Combine(checkpointDir, "metrics.json");
        var cpReplayPath = Path.Combine(checkpointDir, "replay.jsonl");
        var cpHashChecksPath = Path.Combine(checkpointDir, "hash_checks.json");
        var cpArtifactsPath = Path.Combine(checkpointDir, "artifacts.json");

        var cpArgs = BuildSimulationArgs(
            caseDef,
            checkpoint.Tick,
            checkpoint.HashEvery,
            cpManifestPath,
            cpMetricsPath,
            cpReplayPath,
            cpHashChecksPath,
            cpArtifactsPath);
        cpArgs.AddRange(["--checkpoint-out", checkpointRepo]);
        RunHeadlessExpectOk(
            binary,
            root,
            cpArgs,
            $"case `{caseDef.Id}` checkpoint segment (ticks={checkpoint.Tick})");

        var cpManifestBytes = File.ReadAllBytes(cpManifestPath);
        var cpMetricsBytes = File.ReadAllBytes(cpMetricsPath);
        var cpReplayBytes = File.ReadAllBytes(cpReplayPath);
        var cpHashChecksBytes = File.ReadAllBytes(cpHashChecksPath);
        CrossCheckRawArtifacts(cpArtifactsPath, new Dictionary<string, string>
        {
            ["manifest"] = cpManifestPath,
            ["metrics"] = cpMetricsPath,
            ["replay"] = cpReplayPath,
            ["hash_checks"] = cpHashChecksPath,
        }, $"{caseDef.Id}/checkpoint");

        var cpManifest = NormalizeAndValidateManifest(
            cpManifestBytes,
            engine,
            caseDef,
            checkpoint.Tick);
        var cpStateHash = GetString(cpManifest, "state_hash", $"case {caseDef.Id} checkpoint manifest");
        ValidateMetrics(
            cpMetricsBytes,
            engine,
            $"{caseDef.Id}/checkpoint",
            checkpoint.Tick,
            cpStateHash,
            cpManifest);
        ValidateReplay(cpReplayBytes, engine, $"{caseDef.Id}/checkpoint", cpManifest);
        ValidateHashChecks(
            cpHashChecksBytes,
            engine,
            $"{caseDef.Id}/checkpoint",
            checkpoint.HashEvery,
            checkpoint.Tick,
            cpStateHash);

        var cpArtifacts = ParseJsonObjectFile(cpArtifactsPath, $"case {caseDef.Id} checkpoint artifacts");
        var checkpointRef = AsObject(cpArtifacts["checkpoint"], "checkpoint artifacts.checkpoint");
        var checkpointId = GetString(checkpointRef, "checkpoint_id", "checkpoint ref");
        var checkpointRefStateHash = GetString(checkpointRef, "state_hash", "checkpoint ref");
        var checkpointManifestStateHash = GetString(checkpointRef, "manifest_state_hash", "checkpoint ref");
        var snapshotSchemaVersion = GetInt(checkpointRef, "snapshot_schema_version", "checkpoint ref");
        var checkpointRefTick = GetUlong(checkpointRef, "tick", "checkpoint ref");
        if (checkpointRefTick != checkpoint.Tick ||
            checkpointRefStateHash != cpStateHash ||
            snapshotSchemaVersion != 2)
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` checkpoint reference metadata does not match checkpoint run");
        }
        var primaryAtCheckpoint = primary.HashCheckEntries
            .FirstOrDefault(e => e.Tick == checkpoint.Tick);
        if (primaryAtCheckpoint is null || primaryAtCheckpoint.Hash != cpStateHash)
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` checkpoint tick {checkpoint.Tick} state_hash does not match primary hash checks");
        }

        // Verify checkpoint restore through --verify-artifacts.
        var verifyReportPath = Path.Combine(checkpointDir, "verify_report.json");
        RunHeadlessExpectOk(
            binary,
            root,
            [
                "--verify-artifacts",
                cpArtifactsPath,
                "--verify-report",
                verifyReportPath,
            ],
            $"case `{caseDef.Id}` verify-artifacts");
        var verifyReport = ParseJsonObjectFile(
            verifyReportPath,
            $"case {caseDef.Id} verify report");
        if (GetString(verifyReport, "schema", "verify report") != "vitagene.verify-report" ||
            GetInt(verifyReport, "schema_version", "verify report") != 1 ||
            GetString(verifyReport, "status", "verify report") != "ok" ||
            AsArray(verifyReport["failures"], "verify report.failures").Count != 0 ||
            GetString(verifyReport, "restored_state_hash", "verify report") != cpStateHash ||
            GetString(verifyReport, "checkpoint_id", "verify report") != checkpointId)
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` --verify-artifacts checkpoint restore failed");
        }

        // Continue from the checkpoint with the replay runner, verifying the
        // primary hash-check file and comparing the final state hash.
        var continuationReportPath = Path.Combine(checkpointDir, "continuation_report.json");
        var continuationHashesPath = Path.Combine(checkpointDir, "continuation_hash_checks.json");
        RunHeadlessExpectOk(
            binary,
            root,
            [
                "replay",
                "--checkpoint",
                checkpointRepo,
                "--ticks",
                caseDef.Ticks.ToString(CultureInfo.InvariantCulture),
                "--hash-checks",
                primary.HashChecksPath,
                "--hash-every",
                caseDef.HashEvery.ToString(CultureInfo.InvariantCulture),
                "--hash-checks-out",
                continuationHashesPath,
                "--json-out",
                continuationReportPath,
            ],
            $"case `{caseDef.Id}` checkpoint continuation");
        var continuationReport = ParseJsonObjectFile(
            continuationReportPath,
            $"case {caseDef.Id} continuation report");
        var continuationChecksBytes = File.ReadAllBytes(continuationHashesPath);
        var continuationChecks = ValidateHashChecks(
            continuationChecksBytes,
            engine,
            $"{caseDef.Id}/continuation",
            caseDef.HashEvery,
            caseDef.Ticks,
            primary.StateHash);
        var expectedContinuationEntries = primary.HashCheckEntries
            .Where(e => e.Tick >= checkpoint.Tick)
            .ToList();
        if (!continuationChecks.Entries.SequenceEqual(expectedContinuationEntries))
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` continuation hash checks differ from primary subset at/after checkpoint tick");
        }
        if (GetString(continuationReport, "schema", "continuation report") != "vitagene.replay-report" ||
            GetInt(continuationReport, "schema_version", "continuation report") != 1 ||
            GetString(continuationReport, "status", "continuation report") != "compatible" ||
            !GetBool(continuationReport, "compatible", "continuation report") ||
            GetUlong(continuationReport, "start_tick", "continuation report") != checkpoint.Tick ||
            GetUlong(continuationReport, "end_tick", "continuation report") != caseDef.Ticks ||
            GetString(continuationReport, "final_state_hash", "continuation report") != primary.StateHash ||
            GetUlong(continuationReport, "hash_mismatch_count", "continuation report") != 0 ||
            continuationReport["first_mismatching_check"] is not null)
        {
            throw new CorpusError(
                $"case `{caseDef.Id}` checkpoint continuation did not reproduce the direct state hash");
        }
        var compatibility = AsObject(
            continuationReport["compatibility"],
            "continuation report.compatibility");

        var node = new JsonObject
        {
            ["schema"] = "vitagene.scientific-corpus.checkpoint-roundtrip",
            ["schema_version"] = 1,
            ["case"] = caseDef.Id,
            ["scenario"] = caseDef.Scenario,
            ["genome"] = caseDef.Genome,
            ["seed"] = JsonValue.Create(caseDef.Seed),
            ["ticks"] = JsonValue.Create(caseDef.Ticks),
            ["checkpoint_tick"] = JsonValue.Create(checkpoint.Tick),
            ["checkpoint_id"] = checkpointId,
            ["checkpoint_state_hash"] = cpStateHash,
            ["checkpoint_manifest_state_hash"] = checkpointManifestStateHash,
            ["snapshot_schema_version"] = snapshotSchemaVersion,
            ["verify_status"] = GetString(verifyReport, "status", "verify report"),
            ["verify_restored_state_hash"] =
                GetString(verifyReport, "restored_state_hash", "verify report"),
            ["direct_state_hash"] = primary.StateHash,
            ["restored_state_hash"] =
                GetString(continuationReport, "final_state_hash", "continuation report"),
            ["roundtrip_matches"] = true,
            ["continuation"] = new JsonObject
            {
                ["replay_status"] = GetString(continuationReport, "status", "continuation report"),
                ["replay_compatible"] = true,
                ["start_tick"] = continuationReport["start_tick"]?.DeepClone(),
                ["end_tick"] = continuationReport["end_tick"]?.DeepClone(),
                ["replayed_ticks"] = continuationReport["replayed_ticks"]?.DeepClone(),
                ["expected_check_count"] = continuationReport["expected_check_count"]?.DeepClone(),
                ["actual_check_count"] = continuationReport["actual_check_count"]?.DeepClone(),
                ["compared_check_count"] = continuationReport["compared_check_count"]?.DeepClone(),
                ["matching_check_count"] = continuationReport["matching_check_count"]?.DeepClone(),
                ["hash_mismatch_count"] = continuationReport["hash_mismatch_count"]?.DeepClone(),
                ["ignored_prefix_check_count"] =
                    continuationReport["ignored_prefix_check_count"]?.DeepClone(),
                ["compatibility_mode"] =
                    GetString(compatibility, "mode", "continuation report.compatibility"),
                ["hash_checks_blake3"] = Blake3.HashHex(continuationChecksBytes),
                ["hash_checks_size_bytes"] = continuationChecksBytes.Length,
            },
        };
        return CanonicalJsonBytes(node);
    }

    private static JsonObject ParseJsonObjectFile(string path, string context)
    {
        try
        {
            return AsObject(JsonNode.Parse(File.ReadAllText(path)), context);
        }
        catch (JsonException error)
        {
            throw new CorpusError($"{context} is invalid JSON: {error.Message}");
        }
    }

    // ---------------------------------------------------------------------
    // Process execution
    // ---------------------------------------------------------------------

    private static void RunHeadlessExpectOk(
        string binary,
        string root,
        IReadOnlyList<string> args,
        string context)
    {
        var result = RunProcess(binary, root, args);
        if (result.ExitCode != 0)
        {
            var command = "vitagene-headless " + string.Join(" ", args.Select(QuoteArg));
            throw new CorpusError(
                $"{context} failed with exit code {result.ExitCode}\n" +
                $"command: {command}\n" +
                $"stdout: {Truncate(result.Stdout)}\n" +
                $"stderr: {Truncate(result.Stderr)}");
        }
    }

    private static ProcessResult RunProcess(
        string binary,
        string root,
        IReadOnlyList<string> args)
    {
        var info = new ProcessStartInfo
        {
            FileName = binary,
            WorkingDirectory = root,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
        };
        info.Environment.Remove("VITAGENE_ASSETS_DIR");
        info.Environment.Remove("VITAGENE_ASSETS");
        foreach (var arg in args)
        {
            info.ArgumentList.Add(arg);
        }
        using var process = Process.Start(info)
            ?? throw new CorpusError($"failed to start process `{binary}`");
        var stdoutTask = process.StandardOutput.ReadToEndAsync();
        var stderrTask = process.StandardError.ReadToEndAsync();
        if (!process.WaitForExit(RunProcessTimeoutMs))
        {
            try
            {
                process.Kill(entireProcessTree: true);
            }
            catch
            {
                // best effort
            }
            throw new CorpusError(
                $"process timed out after {RunProcessTimeoutMs} ms: {binary} {string.Join(" ", args.Select(QuoteArg))}");
        }
        process.WaitForExit();
        return new ProcessResult(
            process.ExitCode,
            stdoutTask.GetAwaiter().GetResult(),
            stderrTask.GetAwaiter().GetResult());
    }

    private static string QuoteArg(string arg)
    {
        return arg.Any(char.IsWhiteSpace) ? $"\"{arg}\"" : arg;
    }

    private static string Truncate(string text)
    {
        const int limit = 4000;
        var trimmed = text.Trim();
        return trimmed.Length <= limit ? trimmed : trimmed[..limit] + "\n... (truncated)";
    }

    // ---------------------------------------------------------------------
    // Canonical JSON, paths, BLAKE3 and comparison helpers
    // ---------------------------------------------------------------------

    private static byte[] CanonicalJsonBytes(JsonNode node)
    {
        var builder = new StringBuilder();
        WriteCanonicalNode(builder, node, 0);
        builder.Append('\n');
        return new UTF8Encoding(false).GetBytes(builder.ToString());
    }

    private static void WriteCanonicalNode(StringBuilder builder, JsonNode? node, int depth)
    {
        switch (node)
        {
            case null:
                builder.Append("null");
                break;
            case JsonObject obj:
                if (obj.Count == 0)
                {
                    builder.Append("{}");
                    break;
                }
                builder.Append("{\n");
                var index = 0;
                foreach (var property in obj)
                {
                    AppendIndent(builder, depth + 1);
                    builder.Append(JsonValue.Create(property.Key)!.ToJsonString(CompactJsonOptions));
                    builder.Append(": ");
                    WriteCanonicalNode(builder, property.Value, depth + 1);
                    if (++index < obj.Count)
                    {
                        builder.Append(',');
                    }
                    builder.Append('\n');
                }
                AppendIndent(builder, depth);
                builder.Append('}');
                break;
            case JsonArray array:
                if (array.Count == 0)
                {
                    builder.Append("[]");
                    break;
                }
                builder.Append("[\n");
                for (var i = 0; i < array.Count; i++)
                {
                    AppendIndent(builder, depth + 1);
                    WriteCanonicalNode(builder, array[i], depth + 1);
                    if (i + 1 < array.Count)
                    {
                        builder.Append(',');
                    }
                    builder.Append('\n');
                }
                AppendIndent(builder, depth);
                builder.Append(']');
                break;
            default:
                builder.Append(node.ToJsonString(CompactJsonOptions));
                break;
        }
    }

    private static void AppendIndent(StringBuilder builder, int depth)
    {
        builder.Append(' ', depth * 2);
    }

    private static string ValidateRepoRelativePath(string path, string context)
    {
        if (string.IsNullOrEmpty(path) || path.Contains('\\') || Path.IsPathRooted(path)
            || path.StartsWith('/') || Regex.IsMatch(path, "^[A-Za-z]:"))
        {
            throw new CorpusError($"{context} `{path}` must be a repo-relative forward-slash path");
        }
        var normalized = NormalizeRepoRelativePath(path);
        if (normalized != path)
        {
            throw new CorpusError(
                $"{context} `{path}` is not lexically normalized (expected `{normalized}`)");
        }
        return normalized;
    }

    private static string NormalizeRepoRelativePath(string raw)
    {
        var replaced = raw.Replace('\\', '/');
        if (replaced.Length == 0 || replaced.StartsWith('/') || Regex.IsMatch(replaced, "^[A-Za-z]:"))
        {
            throw new CorpusError($"absolute path `{raw}` is not allowed in canonical corpus data");
        }
        var parts = new List<string>();
        foreach (var segment in replaced.Split('/'))
        {
            if (segment.Length == 0 || segment == ".")
            {
                continue;
            }
            if (segment == "..")
            {
                if (parts.Count == 0)
                {
                    throw new CorpusError($"path `{raw}` escapes the repository root");
                }
                parts.RemoveAt(parts.Count - 1);
                continue;
            }
            parts.Add(segment);
        }
        if (parts.Count == 0)
        {
            throw new CorpusError($"path `{raw}` resolves to the repository root");
        }
        return string.Join('/', parts);
    }

    private static string GoldensRootRelative(string caseId, string artifactName)
    {
        return $"{GoldensDir}/{caseId}/{artifactName}";
    }

    private static ArtifactMismatch? CompareArtifactBytes(byte[] expected, byte[] actual)
    {
        if (expected.AsSpan().SequenceEqual(actual))
        {
            return null;
        }
        var minLength = Math.Min(expected.Length, actual.Length);
        var offset = 0;
        while (offset < minLength && expected[offset] == actual[offset])
        {
            offset++;
        }
        var line = 1;
        var column = 1;
        for (var i = 0; i < offset; i++)
        {
            if (expected[i] == (byte)'\n')
            {
                line++;
                column = 1;
            }
            else
            {
                column++;
            }
        }
        var expectedLine = ExtractLine(expected, line);
        var actualLine = ExtractLine(actual, line);
        var expectedByte = offset < expected.Length ? (int?)expected[offset] : null;
        var actualByte = offset < actual.Length ? (int?)actual[offset] : null;

        JsonDiff? diff = null;
        if (TryParseJson(expected, out var expectedJson) && TryParseJson(actual, out var actualJson))
        {
            diff = CompareJsonNodes(expectedJson, actualJson, "$", null);
        }
        return new ArtifactMismatch(
            offset,
            line,
            column,
            expectedByte,
            actualByte,
            expected.Length,
            actual.Length,
            diff?.Path,
            diff?.Tick,
            diff?.Expected,
            diff?.Actual,
            expectedLine,
            actualLine);
    }

    private static bool TryParseJson(byte[] bytes, out JsonNode? node)
    {
        try
        {
            var text = new UTF8Encoding(false, true).GetString(bytes);
            node = JsonNode.Parse(text);
            return true;
        }
        catch
        {
            node = null;
            return false;
        }
    }

    private static JsonDiff? CompareJsonNodes(
        JsonNode? expected,
        JsonNode? actual,
        string path,
        string? tickContext)
    {
        if (expected is null && actual is null)
        {
            return null;
        }
        if (expected is null || actual is null)
        {
            return new JsonDiff(path, tickContext, PreviewNode(expected), PreviewNode(actual));
        }
        var localTick = tickContext;
        if (expected is JsonObject expObj && actual is JsonObject actObj)
        {
            if (expObj.TryGetPropertyValue("tick", out var tickNode) && tickNode is not null)
            {
                localTick = PreviewNode(tickNode);
            }
            foreach (var property in expObj)
            {
                if (!actObj.TryGetPropertyValue(property.Key, out var actualValue))
                {
                    return new JsonDiff(
                        $"{path}.{property.Key}",
                        localTick,
                        PreviewNode(property.Value),
                        "<missing>");
                }
                var child = CompareJsonNodes(
                    property.Value,
                    actualValue,
                    $"{path}.{property.Key}",
                    localTick);
                if (child is not null)
                {
                    return child;
                }
            }
            foreach (var property in actObj)
            {
                if (!expObj.ContainsKey(property.Key))
                {
                    return new JsonDiff(
                        $"{path}.{property.Key}",
                        localTick,
                        "<missing>",
                        PreviewNode(property.Value));
                }
            }
            return null;
        }
        if (expected is JsonArray expArray && actual is JsonArray actArray)
        {
            var shared = Math.Min(expArray.Count, actArray.Count);
            for (var i = 0; i < shared; i++)
            {
                var child = CompareJsonNodes(
                    expArray[i],
                    actArray[i],
                    $"{path}[{i}]",
                    localTick);
                if (child is not null)
                {
                    return child;
                }
            }
            if (expArray.Count != actArray.Count)
            {
                return new JsonDiff(
                    $"{path}[{shared}]",
                    localTick,
                    expArray.Count > shared ? PreviewNode(expArray[shared]) : "<missing>",
                    actArray.Count > shared ? PreviewNode(actArray[shared]) : "<missing>");
            }
            return null;
        }
        var expectedCompact = expected.ToJsonString(CompactJsonOptions);
        var actualCompact = actual.ToJsonString(CompactJsonOptions);
        if (expectedCompact == actualCompact)
        {
            return null;
        }
        return new JsonDiff(path, localTick, expectedCompact, actualCompact);
    }

    private static string PreviewNode(JsonNode? node)
    {
        if (node is null)
        {
            return "<missing>";
        }
        var text = node.ToJsonString(CompactJsonOptions);
        return text.Length <= 160 ? text : text[..157] + "...";
    }

    private static string ExtractLine(byte[] bytes, int lineNumber)
    {
        try
        {
            var text = new UTF8Encoding(false, true).GetString(bytes);
            var lines = text.Split('\n');
            if (lineNumber >= 1 && lineNumber <= lines.Length)
            {
                var line = lines[lineNumber - 1];
                return line.Length <= 240 ? line : line[..237] + "...";
            }
        }
        catch
        {
            // fall through to byte-based line
        }
        return "<unavailable>";
    }

    private static string FormatMismatch(CaseDef caseDef, string artifactName, ArtifactMismatch mismatch)
    {
        var builder = new StringBuilder();
        builder.AppendLine(
            $"case '{caseDef.Id}' artifact '{artifactName}' differs from golden " +
            $"`{GoldensRootRelative(caseDef.Id, artifactName)}`");
        builder.AppendLine(
            $"  first differing byte: {mismatch.ByteOffset} " +
            $"(line {mismatch.Line}, column {mismatch.Column}; " +
            $"expected {mismatch.ExpectedLength} bytes, actual {mismatch.ActualLength} bytes)");
        if (mismatch.ExpectedByte is not null || mismatch.ActualByte is not null)
        {
            builder.AppendLine(
                $"  byte: expected {(mismatch.ExpectedByte is int eb ? $"0x{eb:x2}" : "<eof>")}, " +
                $"actual {(mismatch.ActualByte is int ab ? $"0x{ab:x2}" : "<eof>")}");
        }
        if (mismatch.FieldPath is not null)
        {
            builder.Append("  field: ");
            builder.Append(mismatch.FieldPath);
            if (mismatch.Tick is not null)
            {
                builder.Append($" (tick={mismatch.Tick})");
            }
            builder.AppendLine();
            builder.AppendLine($"  expected: {mismatch.ExpectedValue}");
            builder.AppendLine($"  actual:   {mismatch.ActualValue}");
        }
        builder.AppendLine($"  expected line: {mismatch.ExpectedLine}");
        builder.Append($"  actual line:   {mismatch.ActualLine}");
        return builder.ToString();
    }

    private static JsonObject AsObject(JsonNode? node, string context)
    {
        return node as JsonObject
            ?? throw new CorpusError($"{context} must be a JSON object");
    }

    private static JsonArray AsArray(JsonNode? node, string context)
    {
        return node as JsonArray
            ?? throw new CorpusError($"{context} must be a JSON array");
    }

    private static void RequireOnlyKeys(JsonObject obj, IEnumerable<string> allowed, string context)
    {
        var allowedSet = allowed.ToHashSet(StringComparer.Ordinal);
        foreach (var key in obj.Select(pair => pair.Key))
        {
            if (!allowedSet.Contains(key))
            {
                throw new CorpusError($"{context} contains unknown field `{key}`");
            }
        }
    }

    private static string GetString(JsonObject obj, string key, string context)
    {
        if (!obj.TryGetPropertyValue(key, out var node) || node is null)
        {
            throw new CorpusError($"{context}.{key} is required");
        }
        return AsStringNode(node, $"{context}.{key}");
    }

    private static string AsStringNode(JsonNode node, string context)
    {
        if (node is not JsonValue)
        {
            throw new CorpusError($"{context} must be a string");
        }
        try
        {
            return node.GetValue<string>();
        }
        catch
        {
            throw new CorpusError($"{context} must be a string");
        }
    }

    private static ulong GetUlong(JsonObject obj, string key, string context)
    {
        if (!obj.TryGetPropertyValue(key, out var node) || node is null)
        {
            throw new CorpusError($"{context}.{key} is required");
        }
        return ParseUlongNode(node, $"{context}.{key}");
    }

    private static ulong ParseUlongNode(JsonNode node, string context)
    {
        var text = node.ToJsonString();
        if (!ulong.TryParse(text, NumberStyles.None, CultureInfo.InvariantCulture, out var value))
        {
            throw new CorpusError($"{context} must be an unsigned integer, got {text}");
        }
        return value;
    }

    private static int GetInt(JsonObject obj, string key, string context)
    {
        var value = GetLong(obj, key, context);
        if (value < int.MinValue || value > int.MaxValue)
        {
            throw new CorpusError($"{context}.{key} is out of range");
        }
        return (int)value;
    }

    private static long GetLong(JsonObject obj, string key, string context)
    {
        if (!obj.TryGetPropertyValue(key, out var node) || node is null)
        {
            throw new CorpusError($"{context}.{key} is required");
        }
        var text = node.ToJsonString();
        if (!long.TryParse(text, NumberStyles.Integer, CultureInfo.InvariantCulture, out var value))
        {
            throw new CorpusError($"{context}.{key} must be a signed integer, got {text}");
        }
        return value;
    }

    private static bool GetBool(JsonObject obj, string key, string context)
    {
        if (!obj.TryGetPropertyValue(key, out var node) || node is null)
        {
            throw new CorpusError($"{context}.{key} is required");
        }
        var text = node.ToJsonString();
        if (text == "true")
        {
            return true;
        }
        if (text == "false")
        {
            return false;
        }
        throw new CorpusError($"{context}.{key} must be a boolean, got {text}");
    }

    private static bool IsHex64(string value)
    {
        return value.Length == 64 && value.All(c => (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'));
    }

    private static string CreateCleanWorkDir()
    {
        var dir = Path.Combine(
            Path.GetTempPath(),
            "vitagene-scientific-corpus-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        return dir;
    }

    private static void CleanupDirectory(string dir)
    {
        if (!Directory.Exists(dir))
        {
            return;
        }
        try
        {
            Directory.Delete(dir, recursive: true);
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"scientific-corpus: warning: failed to remove temp dir `{dir}`: {error.Message}");
        }
    }

    // ---------------------------------------------------------------------
    // Self-test
    // ---------------------------------------------------------------------

    private static int RunSelfTest()
    {
        var checks = 0;
        try
        {
            // Official BLAKE3 test vectors for input lengths 0..=3 (input byte i % 251).
            var vectors = new (int Length, string Hash)[]
            {
                (0, "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"),
                (1, "2d3adedff11b61f14c886e35afa036736dcd87a74d27b5c1510225d0f592e213"),
                (2, "7b7015bb92cf0b318037702a6cdd81dee41224f734684c2c122cd6359cb1ee63"),
                (3, "e1be4d7a8ab5560aa4199eea339849ba8e293d55ca0a81006726d184519e647f"),
            };
            foreach (var (length, expectedHash) in vectors)
            {
                var input = new byte[length];
                for (var i = 0; i < length; i++)
                {
                    input[i] = (byte)(i % 251);
                }
                var actualHash = Blake3.HashHex(input);
                if (actualHash != expectedHash)
                {
                    throw new Exception(
                        $"BLAKE3 vector len={length}: expected {expectedHash}, got {actualHash}");
                }
                checks++;
            }

            if (NormalizeRepoRelativePath("assets/scenarios\\..\\genomes/reference/g0_phototroph.asm")
                != "assets/genomes/reference/g0_phototroph.asm")
            {
                throw new Exception("path normalization failed for backslash/..");
            }
            if (NormalizeRepoRelativePath("./tests/./scientific-corpus//inputs/../inputs/x.json")
                != "tests/scientific-corpus/inputs/x.json")
            {
                throw new Exception("path normalization failed for dot segments");
            }
            foreach (var bad in new[] { "/abs/path", "C:/abs/path", "../escape", "..\\escape" })
            {
                var rejected = false;
                try
                {
                    NormalizeRepoRelativePath(bad);
                }
                catch (CorpusError)
                {
                    rejected = true;
                }
                if (!rejected)
                {
                    throw new Exception($"path normalization accepted invalid path `{bad}`");
                }
            }
            checks++;

            var jsonNode = JsonNode.Parse("{\"b\":[1,2],\"a\":{\"x\":true}}")!;
            var canonical = Encoding.UTF8.GetString(CanonicalJsonBytes(jsonNode));
            var expectedCanonical =
                "{\n" +
                "  \"b\": [\n" +
                "    1,\n" +
                "    2\n" +
                "  ],\n" +
                "  \"a\": {\n" +
                "    \"x\": true\n" +
                "  }\n" +
                "}\n";
            if (canonical != expectedCanonical || canonical.Contains('\r'))
            {
                throw new Exception("canonical JSON formatting mismatch");
            }
            checks++;

            var identical = CompareArtifactBytes(
                Encoding.UTF8.GetBytes("{\"a\":1}\n"),
                Encoding.UTF8.GetBytes("{\"a\":1}\n"));
            if (identical is not null)
            {
                throw new Exception("identical artifacts must not produce a mismatch");
            }
            var expectedJson = Encoding.UTF8.GetBytes(
                "{\"samples\":[{\"tick\":60,\"cell_count\":8},{\"tick\":120,\"cell_count\":0}]}\n");
            var actualJson = Encoding.UTF8.GetBytes(
                "{\"samples\":[{\"tick\":60,\"cell_count\":8},{\"tick\":120,\"cell_count\":1}]}\n");
            var mismatch = CompareArtifactBytes(expectedJson, actualJson)
                ?? throw new Exception("expected JSON mismatch");
            if (mismatch.FieldPath != "$.samples[1].cell_count"
                || mismatch.Tick != "120"
                || mismatch.ExpectedValue != "0"
                || mismatch.ActualValue != "1")
            {
                throw new Exception(
                    $"mismatch details wrong: field={mismatch.FieldPath}, tick={mismatch.Tick}, " +
                    $"expected={mismatch.ExpectedValue}, actual={mismatch.ActualValue}");
            }
            var formattedMismatch = FormatMismatch(
                new CaseDef("demo", "d", "assets/scenarios/demo.json", "assets/genomes/demo.asm",
                    42, 120, 20, [], null, []),
                "run_manifest.json",
                mismatch);
            if (!formattedMismatch.Contains("case 'demo'", StringComparison.Ordinal)
                || !formattedMismatch.Contains("artifact 'run_manifest.json'", StringComparison.Ordinal)
                || !formattedMismatch.Contains("field: $.samples[1].cell_count (tick=120)", StringComparison.Ordinal)
                || !formattedMismatch.Contains("expected: 0", StringComparison.Ordinal)
                || !formattedMismatch.Contains("actual:   1", StringComparison.Ordinal))
            {
                throw new Exception($"mismatch report missing details:\n{formattedMismatch}");
            }
            checks++;

            if (CiGuardReason(name => name switch
                {
                    "CI" => "true",
                    _ => null,
                }) is null)
            {
                throw new Exception("CI guard did not detect CI=true");
            }
            if (CiGuardReason(name => name switch
                {
                    "CI" => "0",
                    _ => null,
                }) is not null)
            {
                throw new Exception("CI guard should ignore CI=0");
            }
            if (CiGuardReason(name => name switch
                {
                    "GITHUB_ACTIONS" => "true",
                    _ => null,
                }) is null)
            {
                throw new Exception("CI guard did not detect GITHUB_ACTIONS=true");
            }
            checks++;

            var args = new List<string> { "--width", "32" };
            ValidateExtraArgs(args, "self-test");
            var rejectedArgs = false;
            try
            {
                ValidateExtraArgs(["--seed", "42"], "self-test");
            }
            catch (CorpusError)
            {
                rejectedArgs = true;
            }
            if (!rejectedArgs)
            {
                throw new Exception("reserved arg --seed was accepted in extra args");
            }
            checks++;

            var partialUpdateRejected = false;
            try
            {
                Options.Parse(["--update", "--case", "dark_starvation_extinction"]);
            }
            catch (ArgumentException)
            {
                partialUpdateRejected = true;
            }
            if (!partialUpdateRejected)
            {
                throw new Exception("partial --update option was accepted");
            }
            var dryRunWithoutUpdateRejected = false;
            try
            {
                Options.Parse(["--dry-run"]);
            }
            catch (ArgumentException)
            {
                dryRunWithoutUpdateRejected = true;
            }
            if (!dryRunWithoutUpdateRejected)
            {
                throw new Exception("--dry-run without --update was accepted");
            }
            var dryRunUpdate = Options.Parse(["--update", "--dry-run"]);
            if (!dryRunUpdate.Update || !dryRunUpdate.DryRun)
            {
                throw new Exception("--update --dry-run did not parse");
            }
            checks++;

            var hashes = CanonicalJsonBytes(new JsonObject { ["a"] = 1 });
            if (!hashes.EndsWith((byte)'\n'))
            {
                throw new Exception("canonical JSON must end with LF");
            }
            checks++;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"scientific-corpus self-test: FAILED: {error.Message}");
            return 1;
        }
        Console.WriteLine($"scientific-corpus self-test: ok ({checks} checks)");
        return 0;
    }
}

// Minimal managed BLAKE3 (hash mode only) used for the artifact index and
// self-contained corpus digests. Cross-checked against headless's BLAKE3
// artifact report on every run.
internal static class Blake3
{
    private static readonly uint[] Iv =
    [
        0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A,
        0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19,
    ];

    private static readonly byte[] MessagePermutation =
    [
        2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8,
    ];

    private const uint ChunkStart = 1;
    private const uint ChunkEnd = 2;
    private const uint Parent = 4;
    private const uint Root = 8;
    private const int ChunkLen = 1024;
    private const int BlockLen = 64;

    public static string HashHex(byte[] input)
    {
        return Convert.ToHexStringLower(Hash(input));
    }

    public static byte[] Hash(byte[] input)
    {
        var hasher = new Hasher();
        hasher.Update(input);
        return hasher.Finalize();
    }

    private sealed class Output
    {
        public uint[] Cv;
        public uint[] Words;
        public ulong Counter;
        public uint BlockLenValue;
        public uint Flags;

        public Output(uint[] cv, uint[] words, ulong counter, uint blockLen, uint flags)
        {
            Cv = cv;
            Words = words;
            Counter = counter;
            BlockLenValue = blockLen;
            Flags = flags;
        }

        public uint[] ChainingValue()
        {
            var outWords = Compress(Cv, Words, Counter, BlockLenValue, Flags);
            return outWords[..8];
        }

        public byte[] RootHash()
        {
            var outWords = Compress(Cv, Words, 0, BlockLenValue, Flags | Root);
            var bytes = new byte[32];
            for (var i = 0; i < 8; i++)
            {
                BitConverter.TryWriteBytes(bytes.AsSpan(i * 4, 4), outWords[i]);
            }
            if (!BitConverter.IsLittleEndian)
            {
                for (var i = 0; i < 8; i++)
                {
                    Array.Reverse(bytes, i * 4, 4);
                }
            }
            return bytes;
        }
    }

    private sealed class ChunkState
    {
        private readonly uint[] _cv = (uint[])Iv.Clone();
        private readonly byte[] _buf = new byte[BlockLen];
        private int _bufLen;
        private int _blocksCompressed;
        public readonly ulong ChunkCounter;

        public ChunkState(ulong chunkCounter)
        {
            ChunkCounter = chunkCounter;
        }

        public int Length => _blocksCompressed * BlockLen + _bufLen;

        public void Update(ReadOnlySpan<byte> input)
        {
            while (!input.IsEmpty)
            {
                if (_bufLen == BlockLen)
                {
                    var words = WordsFromBlock(_buf, BlockLen);
                    var flags = _blocksCompressed == 0 ? ChunkStart : 0u;
                    var outWords = Compress(_cv, words, ChunkCounter, BlockLen, flags);
                    Array.Copy(outWords, _cv, 8);
                    _blocksCompressed++;
                    Array.Clear(_buf);
                    _bufLen = 0;
                }
                var take = Math.Min(BlockLen - _bufLen, input.Length);
                input[..take].CopyTo(_buf.AsSpan(_bufLen));
                _bufLen += take;
                input = input[take..];
            }
        }

        public Output Output()
        {
            var words = WordsFromBlock(_buf, _bufLen);
            var flags = (_blocksCompressed == 0 ? ChunkStart : 0u) | ChunkEnd;
            return new Output(_cv, words, ChunkCounter, (uint)_bufLen, flags);
        }
    }

    private sealed class Hasher
    {
        private readonly List<uint[]> _stack = [];
        private ChunkState _chunk = new(0);

        public void Update(byte[] input)
        {
            var offset = 0;
            while (offset < input.Length)
            {
                if (_chunk.Length == ChunkLen)
                {
                    var cv = _chunk.Output().ChainingValue();
                    var totalChunks = _chunk.ChunkCounter + 1;
                    AddChunkChainingValue(cv, totalChunks);
                    _chunk = new ChunkState(totalChunks);
                }
                var take = Math.Min(ChunkLen - _chunk.Length, input.Length - offset);
                _chunk.Update(input.AsSpan(offset, take));
                offset += take;
            }
        }

        public byte[] Finalize()
        {
            var output = _chunk.Output();
            for (var i = _stack.Count - 1; i >= 0; i--)
            {
                output = ParentOutput(_stack[i], output.ChainingValue());
            }
            return output.RootHash();
        }

        private void AddChunkChainingValue(uint[] newCv, ulong totalChunks)
        {
            while ((totalChunks & 1) == 0)
            {
                var left = _stack[^1];
                _stack.RemoveAt(_stack.Count - 1);
                newCv = ParentOutput(left, newCv).ChainingValue();
                totalChunks >>= 1;
            }
            _stack.Add(newCv);
        }
    }

    private static Output ParentOutput(uint[] left, uint[] right)
    {
        var words = new uint[16];
        Array.Copy(left, 0, words, 0, 8);
        Array.Copy(right, 0, words, 8, 8);
        return new Output((uint[])Iv.Clone(), words, 0, BlockLen, Parent);
    }

    private static uint[] WordsFromBlock(byte[] block, int length)
    {
        var words = new uint[16];
        for (var i = 0; i < 16; i++)
        {
            uint word = 0;
            for (var j = 0; j < 4; j++)
            {
                var index = i * 4 + j;
                if (index < length)
                {
                    word |= (uint)block[index] << (j * 8);
                }
            }
            words[i] = word;
        }
        return words;
    }

    private static uint RotateRight(uint value, int bits)
    {
        return (value >> bits) | (value << (32 - bits));
    }

    private static void Mix(
        uint[] state,
        int a,
        int b,
        int c,
        int d,
        uint mx,
        uint my)
    {
        state[a] = unchecked(state[a] + state[b] + mx);
        state[d] = RotateRight(state[d] ^ state[a], 16);
        state[c] = unchecked(state[c] + state[d]);
        state[b] = RotateRight(state[b] ^ state[c], 12);
        state[a] = unchecked(state[a] + state[b] + my);
        state[d] = RotateRight(state[d] ^ state[a], 8);
        state[c] = unchecked(state[c] + state[d]);
        state[b] = RotateRight(state[b] ^ state[c], 7);
    }

    private static uint[] Compress(
        uint[] chainingValue,
        uint[] blockWords,
        ulong counter,
        uint blockLen,
        uint flags)
    {
        var state = new uint[16];
        Array.Copy(chainingValue, 0, state, 0, 8);
        state[8] = Iv[0];
        state[9] = Iv[1];
        state[10] = Iv[2];
        state[11] = Iv[3];
        state[12] = (uint)(counter & 0xFFFF_FFFFUL);
        state[13] = (uint)(counter >> 32);
        state[14] = blockLen;
        state[15] = flags;

        var message = (uint[])blockWords.Clone();
        for (var round = 0; round < 7; round++)
        {
            Mix(state, 0, 4, 8, 12, message[0], message[1]);
            Mix(state, 1, 5, 9, 13, message[2], message[3]);
            Mix(state, 2, 6, 10, 14, message[4], message[5]);
            Mix(state, 3, 7, 11, 15, message[6], message[7]);
            Mix(state, 0, 5, 10, 15, message[8], message[9]);
            Mix(state, 1, 6, 11, 12, message[10], message[11]);
            Mix(state, 2, 7, 8, 13, message[12], message[13]);
            Mix(state, 3, 4, 9, 14, message[14], message[15]);

            var permuted = new uint[16];
            for (var i = 0; i < 16; i++)
            {
                permuted[i] = message[MessagePermutation[i]];
            }
            message = permuted;
        }

        var output = new uint[16];
        for (var i = 0; i < 8; i++)
        {
            output[i] = state[i] ^ state[i + 8];
            output[i + 8] = state[i + 8] ^ chainingValue[i];
        }
        return output;
    }
}
