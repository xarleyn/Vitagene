// Relative markdown link checker for Vitagene documentation.
//
// Scans project documentation, local agent rules and package READMEs.
// External URLs, mailto links and pure anchors are ignored; relative file and
// directory targets must exist. Fenced code blocks and inline code spans are
// skipped so documentation examples do not produce false positives.
//
// Usage:
//   dotnet run --file scripts/check-doc-links.cs [-- --root <path>]
//   dotnet run --file scripts/check-doc-links.cs -- --self-test

using System.Text;
using System.Text.RegularExpressions;

return DocLinkChecker.Run(args);

internal static class DocLinkChecker
{
    private sealed record BrokenLink(string File, int Line, string Target, string Resolved);
    private sealed record ScanResult(
        int FilesScanned,
        int RelativeLinks,
        List<BrokenLink> Broken);

    private sealed class Options
    {
        public string? Root { get; private set; }
        public bool SelfTest { get; private set; }
        public bool ShowHelp { get; private set; }

        public static Options Parse(string[] args)
        {
            var options = new Options();
            for (var i = 0; i < args.Length; i++)
            {
                switch (args[i])
                {
                    case "--root":
                        if (i + 1 >= args.Length)
                        {
                            throw new ArgumentException("missing value for --root");
                        }
                        options.Root = args[++i];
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
            Console.Error.WriteLine($"doc-link-check: {error.Message}");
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

        string root;
        try
        {
            root = ResolveRoot(options.Root);
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"doc-link-check: {error.Message}");
            return 2;
        }

        var result = ScanRepository(root);
        Console.WriteLine(
            $"doc-link-check: scanned {result.FilesScanned} files, " +
            $"{result.RelativeLinks} relative links, {result.Broken.Count} broken");
        foreach (var broken in result.Broken)
        {
            Console.Error.WriteLine(
                $"{broken.File}:{broken.Line}: broken link '{broken.Target}' -> {broken.Resolved}");
        }
        return result.Broken.Count == 0 ? 0 : 1;
    }

    private static void PrintHelp()
    {
        Console.WriteLine(
            """
            Usage: dotnet run --file scripts/check-doc-links.cs [-- --root <path>] [--self-test]

            Checks relative markdown links in:
              docs/**/*.md
              apps/**/*.md, crates/**/*.md, assets/**/*.md, qa/**/*.md
              README* (repository root)
              AGENTS.md (repository root)
              .opencode/**/*.md

            Options:
              --root <path>  repository root (default: nearest parent with rust-toolchain.toml and docs/)
              --self-test    verify the checker against temporary valid/broken fixtures
              --help, -h     show this help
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
                && Directory.Exists(Path.Combine(current, "docs")))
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
            && Directory.Exists(Path.Combine(workspace, "docs")))
        {
            return Path.GetFullPath(workspace);
        }

        throw new InvalidOperationException(
            "could not locate repository root; run from the repository root or pass --root <path>");
    }

    private static List<string> CollectMarkdownFiles(string root)
    {
        var files = new List<string>();

        void AddTree(string directory, string pattern)
        {
            if (!Directory.Exists(directory)) return;
            files.AddRange(Directory.GetFiles(directory, pattern));
            foreach (var child in new DirectoryInfo(directory).EnumerateDirectories())
            {
                if (child.Name is "target" or "obj" or "bin" or "node_modules" or ".git"
                    || child.Attributes.HasFlag(FileAttributes.ReparsePoint)) continue;
                AddTree(child.FullName, pattern);
            }
        }

        foreach (var tree in new[] { "docs", ".opencode", "apps", "crates", "assets", "qa" })
            AddTree(Path.Combine(root, tree), "*.md");

        if (Directory.Exists(root))
        {
            foreach (var path in Directory.GetFiles(root, "README*", SearchOption.TopDirectoryOnly))
            {
                var extension = Path.GetExtension(path);
                if (string.IsNullOrEmpty(extension) || extension.Equals(".md", StringComparison.OrdinalIgnoreCase))
                {
                    files.Add(path);
                }
            }
        }

        var agents = Path.Combine(root, "AGENTS.md");
        if (File.Exists(agents))
        {
            files.Add(agents);
        }

        var unique = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var file in files)
        {
            var full = Path.GetFullPath(file);
            unique[full] = full;
        }

        return unique.Values
            .OrderBy(path => Path.GetRelativePath(root, path).Replace('\\', '/'), StringComparer.Ordinal)
            .ToList();
    }

    private static ScanResult ScanRepository(string root)
    {
        var files = CollectMarkdownFiles(root);
        int relativeLinks = 0;
        var broken = new List<BrokenLink>();

        foreach (var file in files)
        {
            var lines = File.ReadAllLines(file, Encoding.UTF8);
            ParseFileLinks(lines, (lineNumber, target) =>
            {
                var normalized = ValidateTarget(root, file, lineNumber, target, out var skipped);
                if (skipped)
                {
                    return;
                }
                relativeLinks++;
                if (normalized is not null)
                {
                    broken.Add(normalized);
                }
            });
        }

        return new ScanResult(files.Count, relativeLinks, broken);
    }

    private static void ParseFileLinks(
        string[] lines,
        Action<int, string> onTarget)
    {
        char? fenceChar = null;
        var fenceLength = 0;

        for (var index = 0; index < lines.Length; index++)
        {
            var lineNumber = index + 1;
            var line = lines[index];
            var trimmed = line.TrimStart();

            if (fenceChar is null)
            {
                if (TryOpeningFence(trimmed, out var openedChar, out var openedLength))
                {
                    fenceChar = openedChar;
                    fenceLength = openedLength;
                    continue;
                }
            }
            else
            {
                if (IsClosingFence(trimmed, fenceChar.Value, fenceLength))
                {
                    fenceChar = null;
                    fenceLength = 0;
                }
                continue;
            }

            var masked = MaskInlineCode(line);
            foreach (var target in ExtractMarkdownDestinations(masked))
            {
                onTarget(lineNumber, target);
            }
            foreach (Match match in HtmlAttributeRegex.Matches(masked))
            {
                onTarget(lineNumber, match.Groups[1].Value);
            }
            var reference = ReferenceDefinitionRegex.Match(masked);
            if (reference.Success)
            {
                var raw = reference.Groups[1].Value.Trim();
                if (raw.StartsWith('<') && raw.EndsWith('>') && raw.Length >= 2)
                {
                    raw = raw[1..^1];
                }
                onTarget(lineNumber, raw);
            }
        }
    }

    private static bool TryOpeningFence(string trimmedLine, out char fenceChar, out int fenceLength)
    {
        fenceChar = default;
        fenceLength = 0;
        if (trimmedLine.Length < 3)
        {
            return false;
        }
        var first = trimmedLine[0];
        if (first != '`' && first != '~')
        {
            return false;
        }
        var count = 0;
        while (count < trimmedLine.Length && trimmedLine[count] == first)
        {
            count++;
        }
        if (count < 3)
        {
            return false;
        }
        fenceChar = first;
        fenceLength = count;
        return true;
    }

    private static bool IsClosingFence(string trimmedLine, char fenceChar, int minimumLength)
    {
        if (trimmedLine.Length < minimumLength)
        {
            return false;
        }
        var count = 0;
        while (count < trimmedLine.Length && trimmedLine[count] == fenceChar)
        {
            count++;
        }
        if (count < minimumLength)
        {
            return false;
        }
        for (var i = count; i < trimmedLine.Length; i++)
        {
            if (!char.IsWhiteSpace(trimmedLine[i]))
            {
                return false;
            }
        }
        return true;
    }

    private static string MaskInlineCode(string line)
    {
        if (!line.Contains('`'))
        {
            return line;
        }
        var chars = line.ToCharArray();
        var i = 0;
        while (i < chars.Length)
        {
            if (chars[i] != '`')
            {
                i++;
                continue;
            }
            var openStart = i;
            while (i < chars.Length && chars[i] == '`')
            {
                i++;
            }
            var runLength = i - openStart;
            var search = i;
            var closingEnd = -1;
            while (search < chars.Length)
            {
                if (chars[search] != '`')
                {
                    search++;
                    continue;
                }
                var runStart = search;
                while (search < chars.Length && chars[search] == '`')
                {
                    search++;
                }
                if (search - runStart == runLength)
                {
                    closingEnd = search;
                    break;
                }
            }
            if (closingEnd < 0)
            {
                continue;
            }
            for (var p = openStart; p < closingEnd; p++)
            {
                chars[p] = ' ';
            }
            i = closingEnd;
        }
        return new string(chars);
    }

    private static IEnumerable<string> ExtractMarkdownDestinations(string line)
    {
        var searchFrom = 0;
        while (searchFrom < line.Length)
        {
            var closeBracket = line.IndexOf("](", searchFrom, StringComparison.Ordinal);
            if (closeBracket < 0)
            {
                yield break;
            }
            searchFrom = closeBracket + 2;
            if (closeBracket == 0 || line[closeBracket - 1] == '\\')
            {
                continue;
            }

            var p = closeBracket + 2;
            while (p < line.Length && char.IsWhiteSpace(line[p]))
            {
                p++;
            }
            if (p >= line.Length)
            {
                continue;
            }

            string target;
            if (line[p] == '<')
            {
                var end = line.IndexOf('>', p + 1);
                if (end < 0)
                {
                    continue;
                }
                target = line[(p + 1)..end];
                searchFrom = end + 1;
            }
            else
            {
                var start = p;
                var depth = 1;
                while (p < line.Length)
                {
                    var ch = line[p];
                    if (char.IsWhiteSpace(ch))
                    {
                        break;
                    }
                    if (ch == '(')
                    {
                        depth++;
                    }
                    else if (ch == ')')
                    {
                        depth--;
                        if (depth == 0)
                        {
                            break;
                        }
                    }
                    p++;
                }
                target = line[start..p];
                if (p < line.Length && line[p] == ')')
                {
                    searchFrom = p + 1;
                }
            }

            if (!string.IsNullOrWhiteSpace(target))
            {
                yield return target;
            }
        }
    }

    private static readonly Regex HtmlAttributeRegex = new(
        "\\b(?:href|src)\\s*=\\s*[\"']([^\"']+)[\"']",
        RegexOptions.Compiled | RegexOptions.IgnoreCase);

    private static readonly Regex ReferenceDefinitionRegex = new(
        "^\\s{0,3}\\[[^\\]]+\\]:\\s*(\\S+|\\S+\\s+\"[^\"]*\")",
        RegexOptions.Compiled);

    private static BrokenLink? ValidateTarget(
        string root,
        string file,
        int lineNumber,
        string rawTarget,
        out bool skipped)
    {
        skipped = false;
        var target = rawTarget.Trim();
        if (target.Length == 0)
        {
            skipped = true;
            return null;
        }

        if (target.StartsWith('#'))
        {
            skipped = true;
            return null;
        }

        if (Uri.TryCreate(target, UriKind.Absolute, out var absolute)
            && !string.IsNullOrEmpty(absolute.Scheme)
            && !IsWindowsDrivePath(target))
        {
            skipped = true;
            return null;
        }

        if (target.StartsWith("//", StringComparison.Ordinal))
        {
            skipped = true;
            return null;
        }

        var pathPart = target;
        var query = pathPart.IndexOf('?');
        if (query >= 0)
        {
            pathPart = pathPart[..query];
        }
        var fragment = pathPart.IndexOf('#');
        if (fragment >= 0)
        {
            pathPart = pathPart[..fragment];
        }

        if (pathPart.Length == 0)
        {
            skipped = true;
            return null;
        }

        try
        {
            pathPart = Uri.UnescapeDataString(pathPart);
        }
        catch (UriFormatException)
        {
            // Keep the raw target for reporting.
        }

        string resolved;
        if (pathPart.StartsWith('/'))
        {
            resolved = Path.GetFullPath(Path.Combine(root, pathPart.TrimStart('/')));
        }
        else
        {
            var directory = Path.GetDirectoryName(file) ?? root;
            resolved = Path.GetFullPath(Path.Combine(directory, pathPart));
        }

        if (File.Exists(resolved) || Directory.Exists(resolved))
        {
            return null;
        }

        var displayFile = Path.GetRelativePath(root, file).Replace('\\', '/');
        var displayResolved = Path.GetRelativePath(root, resolved).Replace('\\', '/');
        return new BrokenLink(displayFile, lineNumber, target, displayResolved);
    }

    private static bool IsWindowsDrivePath(string target) =>
        target.Length >= 3
        && char.IsAsciiLetter(target[0])
        && target[1] == ':'
        && (target[2] == '\\' || target[2] == '/');

    private static int RunSelfTest()
    {
        var fixture = Path.Combine(
            Path.GetTempPath(),
            "vitagene-doc-links-" + Guid.NewGuid().ToString("N"));
        try
        {
            Directory.CreateDirectory(Path.Combine(fixture, "docs"));
            Directory.CreateDirectory(Path.Combine(fixture, ".opencode", "skills", "demo"));

            File.WriteAllText(Path.Combine(fixture, "README.md"),
                "# Fixture\n\n[docs](docs/a.md)\n");

            File.WriteAllText(Path.Combine(fixture, "docs", "a.md"),
                """
                # A

                [home](../README.md#top)
                [b](b.md)
                [directory](.)
                [external](https://example.com/missing.md)
                [anchor](#section)

                ```text
                [ignored-fence](does-not-exist.md)
                ```

                Inline example: `[ignored-inline](also-missing.md)`.
                """);

            File.WriteAllText(Path.Combine(fixture, "docs", "b.md"),
                "# B\n\n[back to A](a.md)\n");

            File.WriteAllText(Path.Combine(fixture, ".opencode", "skills", "demo", "SKILL.md"),
                "# Skill\n\n[root](../../../README.md)\n");

            foreach (var folder in new[] { "apps/desktop", "crates/sim", "assets/genomes", "qa/fuzz" })
            {
                Directory.CreateDirectory(Path.Combine(fixture, folder));
                File.WriteAllText(Path.Combine(fixture, folder, "README.md"), "[root](../../README.md)");
            }
            Directory.CreateDirectory(Path.Combine(fixture, "qa/fuzz/target"));
            File.WriteAllText(Path.Combine(fixture, "qa/fuzz/target/README.md"), "[generated](missing.md)");
            var valid = ScanFixture(fixture);
            if (valid.FilesScanned != 8 || valid.Broken.Count != 0)
            {
                Console.Error.WriteLine(
                    $"doc-link-check self-test failed: valid fixture scanned {valid.FilesScanned} files " +
                    $"with {valid.Broken.Count} broken links");
                return 1;
            }

            File.WriteAllText(Path.Combine(fixture, "docs", "broken.md"),
                "# Broken\n\n[gone](missing.md)\n");
            File.WriteAllText(Path.Combine(fixture, ".opencode", "skills", "demo", "SKILL.md"),
                "# Skill\n\n[root](../../../README.md)\n[bad](../../../nope.md)\n");

            var invalid = ScanFixture(fixture);
            var docsBroken = invalid.Broken.FirstOrDefault(link =>
                link.File == "docs/broken.md" && link.Line == 3 && link.Target == "missing.md");
            var skillBroken = invalid.Broken.FirstOrDefault(link =>
                link.File == ".opencode/skills/demo/SKILL.md" && link.Line == 4 && link.Target == "../../../nope.md");
            if (docsBroken is null || skillBroken is null || invalid.Broken.Count != 2)
            {
                Console.Error.WriteLine(
                    $"doc-link-check self-test failed: expected 2 exact broken links, got {invalid.Broken.Count}");
                foreach (var link in invalid.Broken)
                {
                    Console.Error.WriteLine(
                        $"  {link.File}:{link.Line}: {link.Target} -> {link.Resolved}");
                }
                return 1;
            }

            Console.WriteLine(
                "doc-link-check self-test: PASS (valid fixture clean; broken links reported with file:line:target)");
            return 0;
        }
        finally
        {
            try
            {
                if (Directory.Exists(fixture))
                {
                    Directory.Delete(fixture, recursive: true);
                }
            }
            catch (IOException)
            {
                // Best-effort cleanup of the temporary self-test fixture.
            }
        }
    }

    private static ScanResult ScanFixture(string root)
    {
        var files = CollectMarkdownFiles(root);
        var broken = new List<BrokenLink>();
        var relativeLinks = 0;

        foreach (var file in files)
        {
            var lines = File.ReadAllLines(file, Encoding.UTF8);
            ParseFileLinks(lines, (lineNumber, rawTarget) =>
            {
                var bad = ValidateTarget(root, file, lineNumber, rawTarget, out var skipped);
                if (skipped)
                {
                    return;
                }
                relativeLinks++;
                if (bad is not null)
                {
                    broken.Add(bad);
                }
            });
        }

        return new ScanResult(files.Count, relativeLinks, broken);
    }
}
