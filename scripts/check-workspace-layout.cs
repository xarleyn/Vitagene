// Check the workspace declared by Cargo, including dev, build, optional and
// target-specific dependencies. Follow all paths between local packages.
// Run from the repository root with dotnet run --file scripts/check-workspace-layout.cs.
using System.Diagnostics;
using System.Text.Json;

try
{
    if (args is ["--self-test"])
    {
        SelfTest();
        Console.WriteLine("Границы слоёв — самопроверка пройдена.");
        return 0;
    }
    if (args.Length != 0)
    {
        Console.Error.WriteLine("dotnet run --file scripts/check-workspace-layout.cs -- [--self-test]");
        return 2;
    }

    var start = new ProcessStartInfo("cargo")
    {
        UseShellExecute = false,
        RedirectStandardOutput = true,
        ArgumentList = { "metadata", "--locked", "--no-deps", "--format-version", "1" }
    };
    using var cargo = Process.Start(start) ?? throw new Exception("Не удалось запустить Cargo.");
    var output = cargo.StandardOutput.ReadToEnd();
    cargo.WaitForExit();
    if (cargo.ExitCode != 0) return cargo.ExitCode;
    using var json = JsonDocument.Parse(output);
    var metadata = json.RootElement;
    var root = metadata.GetProperty("workspace_root").GetString()!;
    string Relative(string dir) => Path.GetRelativePath(root, dir).Replace('\\', '/');
    var packages = metadata.GetProperty("packages").EnumerateArray().Select(p =>
    {
        var dir = Relative(Path.GetDirectoryName(p.GetProperty("manifest_path").GetString()!)!);
        var deps = p.GetProperty("dependencies").EnumerateArray().Select(d =>
            d.TryGetProperty("path", out var path) ? Relative(path.GetString()!) : d.GetProperty("name").GetString()!);
        return new Package(dir, p.GetProperty("name").GetString()!, deps.Distinct().ToArray());
    }).ToArray();

    if (metadata.GetProperty("workspace_members").GetArrayLength() != packages.Length)
        throw new Exception("Cargo вернул неполный список участников.");
    var expected = new List<string> { "apps/desktop", "apps/headless", "qa/bench" };
    foreach (var group in new[] { "sim", "runtime", "ui" })
    {
        var dirs = Directory.GetDirectories(Path.Combine(root, "crates", group));
        if (dirs.Length == 0) throw new Exception($"Пустой слой {group}.");
        expected.AddRange(dirs.Select(Relative));
    }
    Check(packages, expected);
    Console.WriteLine($"Границы слоёв проверены для {packages.Length} пакетов Cargo.");
    return 0;
}
catch (Exception error)
{
    Console.Error.WriteLine($"Ошибка структуры проекта — {error.Message}");
    return 1;
}

static void Check(Package[] packages, IEnumerable<string> expected)
{
    var byDir = packages.ToDictionary(p => p.Dir);
    foreach (var dir in expected)
        if (!byDir.ContainsKey(dir)) throw new Exception($"В рабочем пространстве отсутствует {dir}.");

    Dictionary<string, string[]> ui = new()
    {
        ["kit"] = [],
        ["phenotype"] = ["crates/runtime/render"],
        ["editor"] = ["crates/ui/kit", "crates/sim/genome", "crates/sim/genome-editor"],
        ["leaderboard"] = ["crates/ui/kit", "crates/ui/phenotype", "crates/runtime/analytics",
            "crates/runtime/protocol", "crates/runtime/render"]
    };
    foreach (var package in packages)
    {
        var parts = package.Dir.Split('/');
        var name = parts switch
        {
            ["apps", "desktop" or "headless"] => "vitagene-" + parts[1],
            ["qa", "bench"] => "vitagene-bench",
            ["crates", "ui", var id] when ui.ContainsKey(id) => "vitagene-ui-" + id,
            ["crates", "sim" or "runtime", var id] => "vitagene-" + id,
            _ => throw new Exception($"Недопустимый участник {package.Dir}.")
        };
        if (package.Name != name) throw new Exception($"{package.Dir} ожидает пакет {name}.");
        var isUi = parts[1] == "ui";
        var sim = parts[1] == "sim";
        var graphical = isUi || package.Dir == "apps/desktop";
        var visited = new HashSet<string>();
        Visit(package, package.Name);

        void Visit(Package node, string chain)
        {
            if (!visited.Add(node.Dir)) return;
            foreach (var edge in node.Edges)
            {
                if (!byDir.TryGetValue(edge, out var next))
                {
                    if (edge.Contains('/') || edge.StartsWith("vitagene-")
                        || (!graphical && edge is "gpui" or "gpui_platform")
                        || (sim && edge == "wgpu"))
                        throw new Exception($"{chain} → {edge}");
                    continue;
                }
                var path = $"{chain} → {next.Name}";
                if ((!graphical && edge.StartsWith("crates/ui/"))
                    || edge.StartsWith("apps/") || edge == "qa/bench"
                    || (sim && edge is "crates/runtime/gpu" or "crates/runtime/render")
                    || (isUi && node == package && !ui[parts[2]].Contains(edge)))
                    throw new Exception(path);
                Visit(next, path);
            }
        }
    }
}

static void SelfTest()
{
    var core = new Package("crates/sim/core", "vitagene-core", []);
    var analytics = new Package("crates/runtime/analytics", "vitagene-analytics", []);
    var kit = new Package("crates/ui/kit", "vitagene-ui-kit", ["gpui"]);
    var desktop = new Package("apps/desktop", "vitagene-desktop", [kit.Dir, "gpui_platform"]);
    Check([core with { Edges = [analytics.Dir] }, analytics, kit, desktop], [core.Dir]);
    Reject([core with { Edges = ["gpui"] }], "gpui");
    Reject([analytics with { Edges = ["gpui_platform"] }], "gpui_platform");
    Reject([core with { Edges = [analytics.Dir] }, analytics with { Edges = ["wgpu"] }], "analytics → wgpu");
    Reject([core with { Edges = [kit.Dir] }, kit], kit.Name);
    Reject([core with { Edges = [desktop.Dir] }, desktop, kit], desktop.Name);
    Reject([kit with { Edges = [core.Dir] }, core], core.Name);
    Reject([new Package("qa/fuzz", "vitagene-fuzz", [])], "qa/fuzz");
    Reject([new Package("crates/extra", "vitagene-extra", [])], "crates/extra");
    Reject([core], "apps/headless", ["apps/headless"]);

    static void Reject(Package[] sample, string reason, string[]? expected = null)
    {
        try { Check(sample, expected ?? []); }
        catch (Exception ex) when (ex.Message.Contains(reason, StringComparison.Ordinal)) { return; }
        throw new Exception($"Проверка пропустила нарушение {reason}.");
    }
}

record Package(string Dir, string Name, string[] Edges);
