// Release packaging, asset staging and checksums for Vitagene (Windows + Linux).
//
// Builds deterministic archives for the headless CLI, MCP adapter, benchmark
// runner and desktop shell. Each archive contains the executable, the
// `genomes/` + `scenarios/` data tree, LICENSE, CHANGELOG.md and README files.
// Linux archives are `.tar.gz` with executable permissions; Windows archives
// are `.zip`. Every archive gets a `.sha256` sidecar and the invocation writes
// `SHA256SUMS-<os>-<arch>.txt`.
//
// Usage:
//   dotnet run --file scripts/package-release.cs -- --bin-dir target/release --out-dir dist --os linux --arch x86_64
//   dotnet run --file scripts/package-release.cs -- --os windows --arch x86_64
//   dotnet run --file scripts/package-release.cs -- --self-test

using System.Formats.Tar;
using System.IO.Compression;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

return ReleasePackager.Run(args);

internal static class ReleasePackager
{
    private const string FixedTimestampIso = "2020-01-01T00:00:00Z";

    private sealed record Product(string Id, string BinaryStem, bool IncludeHeadlessReadme);

    private static readonly Product[] AllProducts =
    [
        new("vitagene-headless", "vitagene-headless", true),
        new("vitagene-mcp", "vitagene-mcp", false),
        new("vitagene-bench", "vitagene-bench", false),
        new("vitagene-desktop", "vitagene-desktop", false),
    ];

    private sealed record ArchiveEntry(string SourcePath, string EntryName, bool Executable);

    private sealed class Options
    {
        public string? Root { get; private set; }
        public string? BinDir { get; private set; }
        public string? OutDir { get; private set; }
        public string? Os { get; private set; }
        public string? Arch { get; private set; }
        public string? Version { get; private set; }
        public string[]? Products { get; private set; }
        public bool SelfTest { get; private set; }
        public bool DryRun { get; private set; }
        public bool ShowHelp { get; private set; }

        public static Options Parse(string[] args)
        {
            var options = new Options();
            for (var i = 0; i < args.Length; i++)
            {
                switch (args[i])
                {
                    case "--root":
                        options.Root = RequireValue(args, ref i, "--root");
                        break;
                    case "--bin-dir":
                        options.BinDir = RequireValue(args, ref i, "--bin-dir");
                        break;
                    case "--out-dir":
                        options.OutDir = RequireValue(args, ref i, "--out-dir");
                        break;
                    case "--os":
                        options.Os = RequireValue(args, ref i, "--os");
                        break;
                    case "--arch":
                        options.Arch = RequireValue(args, ref i, "--arch");
                        break;
                    case "--version":
                        options.Version = RequireValue(args, ref i, "--version");
                        break;
                    case "--products":
                        options.Products = RequireValue(args, ref i, "--products")
                            .Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
                        break;
                    case "--self-test":
                        options.SelfTest = true;
                        break;
                    case "--dry-run":
                        options.DryRun = true;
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

    public static int Run(string[] args)
    {
        Options options;
        try
        {
            options = Options.Parse(args);
        }
        catch (ArgumentException error)
        {
            Console.Error.WriteLine($"release-package: {error.Message}");
            return 2;
        }

        if (options.ShowHelp)
        {
            PrintHelp();
            return 0;
        }
        if (options.SelfTest)
        {
            try
            {
                RunSelfTest();
                Console.WriteLine("release-package: self-test ok");
                return 0;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine($"release-package: self-test failed: {error.Message}");
                return 1;
            }
        }

        try
        {
            var root = ResolveRoot(options.Root);
            var version = string.IsNullOrWhiteSpace(options.Version)
                ? ReadWorkspaceVersion(root)
                : options.Version.Trim();
            ValidateMetadata(root, version);
            var os = NormalizeOs(options.Os ?? DefaultOs());
            var arch = NormalizeArch(options.Arch ?? DefaultArch());
            var binDir = ResolvePath(root, options.BinDir ?? Path.Combine("target", "release"));
            var outDir = ResolvePath(root, options.OutDir ?? "dist");
            var products = ResolveProducts(options.Products, root, binDir, os);
            if (options.DryRun)
            {
                foreach (var product in products)
                {
                    var entries = CollectEntries(root, binDir, os, product);
                    Console.WriteLine($"release-package: {ArchiveName(product.Id, version, os, arch)} ({entries.Count} files, dry run)");
                    foreach (var entry in entries) Console.WriteLine($"  {entry.EntryName}");
                }
                return 0;
            }
            Directory.CreateDirectory(outDir);

            var checksumLines = new List<string>();
            foreach (var product in products)
            {
                var archiveName = ArchiveName(product.Id, version, os, arch);
                var archivePath = Path.Combine(outDir, archiveName);
                PackageProduct(root, binDir, os, product, archivePath, version);
                var hash = Sha256Hex(archivePath);
                var sidecar = archivePath + ".sha256";
                File.WriteAllText(sidecar, $"{hash}  {archiveName}\n", Utf8NoBom);
                checksumLines.Add($"{hash}  {archiveName}");
                Console.WriteLine($"release-package: {archiveName} sha256={hash}");
            }

            var checksumFile = Path.Combine(outDir, $"SHA256SUMS-{os}-{arch}.txt");
            File.WriteAllText(checksumFile, string.Join('\n', checksumLines) + "\n", Utf8NoBom);
            Console.WriteLine($"release-package: checksums {Path.GetFileName(checksumFile)}");
            return 0;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"release-package: {error.Message}");
            return 1;
        }
    }

    private static readonly Encoding Utf8NoBom = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false);

    private static void PrintHelp()
    {
        Console.WriteLine(
            """
            Usage: dotnet run --file scripts/package-release.cs [-- options]

            Options:
              --root <path>       repository root (default: nearest parent with rust-toolchain.toml and Cargo.toml)
              --bin-dir <dir>     directory with compiled binaries (default: target/release)
              --out-dir <dir>     output directory (default: dist)
              --os <os>           windows | linux (default: host OS; macOS is unsupported)
              --arch <arch>       artifact arch label (default: host architecture, e.g. x86_64)
              --version <semver>  release version (default: [workspace.package] version in Cargo.toml)
              --products <list>   comma-separated subset of vitagene-headless,vitagene-mcp,vitagene-bench,vitagene-desktop
              --self-test         verify archive staging, extraction listing and checksum logic
              --dry-run           validate inputs and list archive contents without writing files
              --help, -h          show this help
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
                && File.Exists(Path.Combine(current, "Cargo.toml"))
                && Directory.Exists(Path.Combine(current, "assets", "genomes")))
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
            && File.Exists(Path.Combine(workspace, "Cargo.toml")))
        {
            return Path.GetFullPath(workspace);
        }
        throw new InvalidOperationException(
            "could not locate repository root; run from the repository root or pass --root <path>");
    }

    private static string ResolvePath(string root, string path)
    {
        return Path.IsPathRooted(path) ? Path.GetFullPath(path) : Path.GetFullPath(Path.Combine(root, path));
    }

    private static string DefaultOs()
    {
        if (OperatingSystem.IsWindows())
        {
            return "windows";
        }
        if (OperatingSystem.IsLinux())
        {
            return "linux";
        }
        throw new PlatformNotSupportedException("release packaging supports Windows and Linux only (no macOS)");
    }

    private static string DefaultArch()
    {
        return RuntimeInformation.OSArchitecture switch
        {
            Architecture.X64 => "x86_64",
            Architecture.Arm64 => "aarch64",
            var other => other.ToString().ToLowerInvariant(),
        };
    }

    private static string NormalizeOs(string os)
    {
        var normalized = os.Trim().ToLowerInvariant();
        return normalized switch
        {
            "windows" or "win" or "win64" => "windows",
            "linux" => "linux",
            "macos" or "darwin" or "osx" => throw new ArgumentException(
                "macOS is not a supported release target (Windows + Linux only)"),
            _ => throw new ArgumentException($"unsupported --os `{os}`: expected windows or linux"),
        };
    }

    private static string NormalizeArch(string arch)
    {
        var normalized = arch.Trim().ToLowerInvariant();
        return normalized switch
        {
            "x86_64" or "amd64" or "x64" => "x86_64",
            "aarch64" or "arm64" => "aarch64",
            _ => throw new ArgumentException($"unsupported --arch `{arch}`"),
        };
    }

    private static string ReadWorkspaceVersion(string root)
    {
        var path = Path.Combine(root, "Cargo.toml");
        if (!File.Exists(path))
        {
            throw new FileNotFoundException("Cargo.toml not found", path);
        }
        var inWorkspacePackage = false;
        foreach (var rawLine in File.ReadLines(path))
        {
            var line = rawLine.Trim();
            if (line.StartsWith('[') && line.EndsWith(']'))
            {
                inWorkspacePackage = line == "[workspace.package]";
                continue;
            }
            if (inWorkspacePackage && line.StartsWith("version", StringComparison.Ordinal))
            {
                var (key, value) = SplitTomlAssignment(line);
                if (key == "version" && !string.IsNullOrWhiteSpace(value))
                {
                    return value.Trim('"');
                }
            }
        }
        throw new InvalidOperationException("workspace.package.version not found in Cargo.toml");
    }

    private static (string Key, string Value) SplitTomlAssignment(string line)
    {
        var index = line.IndexOf('=');
        if (index < 0)
        {
            return (line, string.Empty);
        }
        return (line[..index].Trim(), line[(index + 1)..].Trim());
    }

    private static void ValidateMetadata(string root, string version)
    {
        var workspaceVersion = ReadWorkspaceVersion(root);
        if (workspaceVersion != version)
        {
            throw new InvalidOperationException(
                $"release version {version} does not match workspace.package.version {workspaceVersion}");
        }
        foreach (var relative in new[]
        {
            "apps/headless/Cargo.toml",
            "apps/desktop/Cargo.toml",
            "crates/runtime/mcp/Cargo.toml",
            "qa/bench/Cargo.toml",
        })
        {
            var manifestPath = Path.Combine(root, relative);
            if (!File.Exists(manifestPath))
            {
                throw new FileNotFoundException($"package manifest not found: {relative}", manifestPath);
            }
            var manifest = File.ReadAllText(manifestPath);
            if (!manifest.Contains("version.workspace = true", StringComparison.Ordinal))
            {
                throw new InvalidOperationException(
                    $"{relative} must inherit version.workspace = true for consistent release metadata");
            }
            if (!manifest.Contains("publish.workspace = true", StringComparison.Ordinal))
            {
                throw new InvalidOperationException(
                    $"{relative} must inherit publish.workspace = true for consistent release metadata");
            }
        }
        foreach (var required in new[]
        {
            "LICENSE",
            "CHANGELOG.md",
            "README.md",
            "apps/headless/README.md",
            "assets/genomes/reference/g0_phototroph.asm",
            "assets/scenarios/genesis_phototroph.json",
        })
        {
            var path = Path.Combine(root, required);
            if (!File.Exists(path))
            {
                throw new FileNotFoundException($"required release input missing: {required}", path);
            }
        }
        var changelog = File.ReadAllText(Path.Combine(root, "CHANGELOG.md"));
        if (!changelog.Contains($"[{version}]", StringComparison.Ordinal))
        {
            throw new InvalidOperationException(
                $"CHANGELOG.md has no [{version}] entry; add release notes before packaging");
        }
    }

    private static List<Product> ResolveProducts(string[]? requested, string root, string binDir, string os)
    {
        if (requested is null || requested.Length == 0)
        {
            var missing = AllProducts
                .Select(product => product)
                .Where(product => !File.Exists(BinaryPath(binDir, product, os)))
                .Select(product => product.Id)
                .ToArray();
            if (missing.Length > 0)
            {
                throw new FileNotFoundException(
                    $"binaries not found in {binDir}: {string.Join(", ", missing)}; build with cargo build --release first");
            }
            return AllProducts.ToList();
        }
        var result = new List<Product>();
        foreach (var id in requested)
        {
            var product = AllProducts.FirstOrDefault(item => item.Id == id)
                ?? throw new ArgumentException($"unknown product `{id}`");
            result.Add(product);
        }
        return result;
    }

    private static string BinaryPath(string binDir, Product product, string os)
    {
        return Path.Combine(binDir, os == "windows" ? product.BinaryStem + ".exe" : product.BinaryStem);
    }

    private static string ArchiveName(string productId, string version, string os, string arch)
    {
        var extension = os == "windows" ? ".zip" : ".tar.gz";
        return $"{productId}-{version}-{os}-{arch}{extension}";
    }

    private static List<ArchiveEntry> CollectEntries(string root, string binDir, string os, Product product)
    {
        var binaryPath = BinaryPath(binDir, product, os);
        if (!File.Exists(binaryPath))
        {
            throw new FileNotFoundException($"binary not found: {binaryPath}", binaryPath);
        }
        var entries = new List<ArchiveEntry>
        {
            new(binaryPath, Path.GetFileName(binaryPath), true),
        };
        AddTree(entries, Path.Combine(root, "assets", "genomes", "reference"), "genomes/reference", "*.asm", false);
        AddTree(entries, Path.Combine(root, "assets", "scenarios"), "scenarios", "*.json", false);
        AddFile(entries, Path.Combine(root, "LICENSE"), "LICENSE", false);
        AddFile(entries, Path.Combine(root, "CHANGELOG.md"), "CHANGELOG.md", false);
        var readme = Path.Combine(root, "README.md");
        AddFile(entries, readme, "README.md", false);
        // Ship the README gallery without picking up unrelated local screenshots.
        var images = Regex.Matches(File.ReadAllText(readme), """(?:\]\(|src=")(assets/readme/[a-z0-9_-]+\.png)[)"]""")
            .Select(match => match.Groups[1].Value).Distinct().Order(StringComparer.Ordinal);
        foreach (var image in images)
        {
            AddFile(entries, Path.Combine(root, image), image, false);
        }
        if (product.IncludeHeadlessReadme)
        {
            AddFile(entries, Path.Combine(root, "apps", "headless", "README.md"), "README-headless.md", false);
        }
        return entries;
    }

    private static void PackageProduct(
        string root, string binDir, string os, Product product, string archivePath, string version)
    {
        var entries = CollectEntries(root, binDir, os, product);
        if (os == "windows")
        {
            CreateZip(archivePath, entries);
        }
        else
        {
            CreateTarGz(archivePath, entries);
        }
        Console.WriteLine($"release-package: staged {product.Id} {version} ({entries.Count} files)");
    }

    private static void AddTree(
        List<ArchiveEntry> entries,
        string directory,
        string entryPrefix,
        string pattern,
        bool executable)
    {
        if (!Directory.Exists(directory))
        {
            throw new DirectoryNotFoundException($"asset directory missing: {directory}");
        }
        foreach (var file in Directory.GetFiles(directory, pattern).OrderBy(path => path, StringComparer.Ordinal))
        {
            AddFile(entries, file, $"{entryPrefix}/{Path.GetFileName(file)}", executable);
        }
    }

    private static void AddFile(List<ArchiveEntry> entries, string source, string entryName, bool executable)
    {
        if (!File.Exists(source))
        {
            throw new FileNotFoundException($"release input missing: {source}", source);
        }
        entries.Add(new ArchiveEntry(source, entryName.Replace('\\', '/'), executable));
    }

    private static DateTimeOffset FixedTimestamp()
    {
        return DateTimeOffset.Parse(FixedTimestampIso, System.Globalization.CultureInfo.InvariantCulture);
    }

    private static void CreateZip(string archivePath, IReadOnlyList<ArchiveEntry> entries)
    {
        if (File.Exists(archivePath))
        {
            File.Delete(archivePath);
        }
        using var stream = new FileStream(archivePath, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        using var archive = new ZipArchive(stream, ZipArchiveMode.Create);
        var timestamp = FixedTimestamp();
        foreach (var entry in entries)
        {
            var zipEntry = archive.CreateEntry(entry.EntryName, CompressionLevel.Optimal);
            zipEntry.LastWriteTime = timestamp;
            using var input = File.OpenRead(entry.SourcePath);
            using var output = zipEntry.Open();
            input.CopyTo(output);
        }
    }

    private static void CreateTarGz(string archivePath, IReadOnlyList<ArchiveEntry> entries)
    {
        if (File.Exists(archivePath))
        {
            File.Delete(archivePath);
        }
        using var file = new FileStream(archivePath, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        using var gzip = new GZipStream(file, CompressionLevel.SmallestSize, leaveOpen: false);
        using (var writer = new TarWriter(gzip, TarEntryFormat.Pax, leaveOpen: true))
        {
            var timestamp = FixedTimestamp();
            foreach (var entry in entries)
            {
                var mode = entry.Executable
                    ? UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute
                        | UnixFileMode.GroupRead | UnixFileMode.GroupExecute
                        | UnixFileMode.OtherRead | UnixFileMode.OtherExecute
                    : UnixFileMode.UserRead | UnixFileMode.UserWrite
                        | UnixFileMode.GroupRead | UnixFileMode.OtherRead;
                using var input = File.OpenRead(entry.SourcePath);
                var tarEntry = new PaxTarEntry(TarEntryType.RegularFile, entry.EntryName)
                {
                    ModificationTime = timestamp,
                    Mode = mode,
                    DataStream = input,
                };
                writer.WriteEntry(tarEntry);
            }
        }
    }

    private static string Sha256Hex(string path)
    {
        using var stream = File.OpenRead(path);
        var hash = SHA256.HashData(stream);
        return Convert.ToHexString(hash).ToLowerInvariant();
    }

    private static void RunSelfTest()
    {
        var root = Path.Combine(Path.GetTempPath(), $"vitagene-package-selftest-{Environment.ProcessId}-{Guid.NewGuid():N}");
        try
        {
            Directory.CreateDirectory(root);
            var binDir = Path.Combine(root, "bin");
            var outDir = Path.Combine(root, "out");
            Directory.CreateDirectory(binDir);
            Directory.CreateDirectory(Path.Combine(root, "assets", "genomes", "reference"));
            Directory.CreateDirectory(Path.Combine(root, "assets", "scenarios"));
            Directory.CreateDirectory(Path.Combine(root, "apps", "headless"));
            File.WriteAllText(Path.Combine(root, "Cargo.toml"),
                "[workspace]\nmembers = [\"apps/headless\"]\n\n[workspace.package]\nversion = \"9.9.9\"\n");
            File.WriteAllText(Path.Combine(root, "LICENSE"), "Fixture license\n");
            File.WriteAllText(Path.Combine(root, "CHANGELOG.md"), "# Changelog\n\n## [9.9.9] - 2026-01-01\n");
            Directory.CreateDirectory(Path.Combine(root, "assets", "readme"));
            File.WriteAllText(Path.Combine(root, "assets/readme/world.png"), "world");
            File.WriteAllText(Path.Combine(root, "assets/readme/cell.png"), "cell");
            File.WriteAllText(Path.Combine(root, "assets/readme/draft.png"), "draft");
            File.WriteAllText(Path.Combine(root, "README.md"),
                "# Vitagene\n![World](assets/readme/world.png)\n<img src=\"assets/readme/cell.png\">\n");
            File.WriteAllText(Path.Combine(root, "apps/headless/README.md"), "# Headless\n");
            foreach (var member in new[]
            {
                "apps/headless/Cargo.toml",
                "apps/desktop/Cargo.toml",
                "crates/runtime/mcp/Cargo.toml",
                "qa/bench/Cargo.toml",
            })
            {
                var path = Path.Combine(root, member);
                Directory.CreateDirectory(Path.GetDirectoryName(path)!);
                File.WriteAllText(path,
                    "[package]\nname = \"selftest\"\nversion.workspace = true\npublish.workspace = true\n");
            }
            File.WriteAllText(Path.Combine(root, "assets", "genomes/reference/g0_phototroph.asm"), "GENE Idle\n    HALT\nEND\n");
            File.WriteAllText(Path.Combine(root, "assets", "scenarios/genesis_phototroph.json"), "{\"name\":\"genesis_phototroph\"}\n");
            foreach (var product in AllProducts)
            {
                File.WriteAllText(Path.Combine(binDir, product.BinaryStem), $"fake-{product.Id}-linux");
                File.WriteAllText(Path.Combine(binDir, product.BinaryStem + ".exe"), $"fake-{product.Id}-windows");
            }

            var windowsOut = Path.Combine(outDir, "windows");
            Directory.CreateDirectory(windowsOut);
            foreach (var product in AllProducts)
            {
                var name = ArchiveName(product.Id, "9.9.9", "windows", "x86_64");
                var path = Path.Combine(windowsOut, name);
                PackageProduct(root, binDir, "windows", product, path, "9.9.9");
                var hash = Sha256Hex(path);
                File.WriteAllText(path + ".sha256", $"{hash}  {name}\n", Utf8NoBom);
                using var zip = ZipFile.OpenRead(path);
                var names = zip.Entries.Select(entry => entry.FullName).ToHashSet();
                if (names.Contains("assets/readme/draft.png"))
                {
                    throw new InvalidOperationException($"self-test: zip {name} includes a draft");
                }
                foreach (var expected in new[]
                {
                    product.BinaryStem + ".exe",
                    "assets/readme/world.png",
                    "assets/readme/cell.png",
                    "genomes/reference/g0_phototroph.asm",
                    "scenarios/genesis_phototroph.json",
                    "LICENSE",
                    "CHANGELOG.md",
                    "README.md",
                })
                {
                    if (!names.Contains(expected))
                    {
                        throw new InvalidOperationException($"self-test: zip {name} missing `{expected}`");
                    }
                }
            }

            var linuxOut = Path.Combine(outDir, "linux");
            Directory.CreateDirectory(linuxOut);
            foreach (var product in AllProducts)
            {
                var name = ArchiveName(product.Id, "9.9.9", "linux", "x86_64");
                var path = Path.Combine(linuxOut, name);
                PackageProduct(root, binDir, "linux", product, path, "9.9.9");
                var hash = Sha256Hex(path);
                if (hash.Length != 64)
                {
                    throw new InvalidOperationException($"self-test: bad sha256 for {name}");
                }
                using var file = File.OpenRead(path);
                using var gzip = new GZipStream(file, CompressionMode.Decompress);
                using var reader = new TarReader(gzip);
                var names = new HashSet<string>(StringComparer.Ordinal);
                var executable = false;
                TarEntry? entry;
                while ((entry = reader.GetNextEntry()) is not null)
                {
                    names.Add(entry.Name);
                    if (entry.Name == product.BinaryStem && entry.Mode.HasFlag(UnixFileMode.UserExecute))
                    {
                        executable = true;
                    }
                }
                if (!names.Contains(product.BinaryStem)
                    || !names.Contains("assets/readme/world.png")
                    || !names.Contains("assets/readme/cell.png")
                    || names.Contains("assets/readme/draft.png")
                    || !names.Contains("genomes/reference/g0_phototroph.asm")
                    || !names.Contains("scenarios/genesis_phototroph.json")
                    || !names.Contains("LICENSE")
                    || !names.Contains("CHANGELOG.md"))
                {
                    throw new InvalidOperationException($"self-test: tar {name} missing required entries");
                }
                if (!executable)
                {
                    throw new InvalidOperationException($"self-test: tar {name} binary is not executable");
                }
            }

            ValidateMetadata(root, "9.9.9");
            var missing = false;
            try
            {
                ValidateMetadata(root, "1.0.0");
            }
            catch (InvalidOperationException)
            {
                missing = true;
            }
            if (!missing)
            {
                throw new InvalidOperationException("self-test: version mismatch was not rejected");
            }
        }
        finally
        {
            if (Directory.Exists(root))
            {
                Directory.Delete(root, recursive: true);
            }
        }
    }
}
