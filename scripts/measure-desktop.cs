// Windows, from the workspace root. Requires a built desktop binary.
// dotnet run --file scripts/measure-desktop.cs -- --profile release --tag baseline-release --seconds 60
// Only the window owned by the child process is asked to close.

using System.Diagnostics;
using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;

CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
try
{
    var profile = "release";
    string? tag = null;
    var seconds = 60;
    var dryRun = false;
    for (var i = 0; i < args.Length; i++)
    {
        switch (args[i])
        {
            case "--profile" when i + 1 < args.Length: profile = args[++i]; break;
            case "--tag" when i + 1 < args.Length: tag = args[++i]; break;
            case "--seconds" when i + 1 < args.Length: seconds = int.Parse(args[++i]); break;
            case "--dry-run": dryRun = true; break;
            default: throw new ArgumentException($"Неизвестный или неполный параметр {args[i]}");
        }
    }
    if (!OperatingSystem.IsWindows() || profile is not ("release" or "debug") ||
        seconds is < 10 or > 600 || tag == null || !Regex.IsMatch(tag, @"\A[a-zA-Z0-9][a-zA-Z0-9_-]{0,62}\z"))
        throw new ArgumentException("Нужны Windows, --profile debug|release, --tag имя и --seconds от 10 до 600.");

    var root = Directory.GetCurrentDirectory();
    var exe = Path.Combine(root, "target", profile, "vitagene-desktop.exe");
    var dest = Path.Combine(root, "out", "benchmarks", tag);
    if (!File.Exists(exe) || !File.Exists("apps/desktop/Cargo.toml"))
        throw new FileNotFoundException($"Запусти из корня Vitagene после сборки {exe}");
    if (Path.Exists(dest))
        throw new IOException($"Каталог уже занят, выбери другой --tag для {dest}");
    Console.WriteLine($"{exe} · {seconds} с · {dest}");
    if (dryRun) return 0;
    var local = Path.Combine(dest, "Vitagene");
    Directory.CreateDirectory(local);
    using (var file = Create(Path.Combine(local, "ui_session.txt")))
        file.WriteLine("version=1\nlanguage=ru\nui_scale=100\ncolor_mode=phenotype_natural\nonboarding_dismissed=true\ndev_mode=false");

    var start = new ProcessStartInfo(exe)
    {
        WorkingDirectory = root, UseShellExecute = false, CreateNoWindow = true,
        RedirectStandardError = true, StandardErrorEncoding = Encoding.UTF8,
    };
    start.Environment["LOCALAPPDATA"] = dest;
    start.Environment["VITAGENE_DATA_DIR"] = Path.Combine(dest, "world");
    var path = Path.Combine(dest, "desktop.log");
    using (var log = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.Read))
    using (var process = Process.Start(start) ?? throw new Exception("Приложение не запустилось"))
    {
        var copying = process.StandardError.BaseStream.CopyToAsync(log);
        Console.WriteLine($"PID {process.Id} · {File.GetLastWriteTimeUtc(exe):O}");
        if (process.WaitForExit(seconds * 1000))
            throw new Exception($"Приложение завершилось раньше времени с кодом {process.ExitCode}, см. {path}");
        process.Refresh();
        if (!process.CloseMainWindow() || !process.WaitForExit(15000))
            throw new Exception($"Не удалось закрыть своё окно PID {process.Id}");
        await copying;
        if (process.ExitCode != 0) throw new Exception($"Код завершения {process.ExitCode}, см. {path}");
    }

    // The logger samples every 90 frames. Only fps and frame_ms are smoothed.
    var pattern = new Regex(@" simbridge .* speed=1/1 tick=(\d+).*? cells=(\d+).*? visible=(\d+).*? fps=([\d.]+) frame_ms=([\d.]+) viewport_cpu_ms=([\d.]+).*?\[build=([\d.]+).*? cells=([\d.]+)\].*? notices_errors=(\d+)");
    var rows = File.ReadLines(path).Select(line => pattern.Match(line)).Where(m => m.Success)
        .Select(m => m.Groups.Cast<Group>().Skip(1).Select(g => double.Parse(g.Value)).ToArray())
        .Where(r => r[3] > 0 && r[2] > 0).ToArray();
    if (rows.Length == 0) throw new Exception($"Нет отсчётов при работающей симуляции ×1, см. {path}");
    using var csv = Create(Path.Combine(dest, "samples.csv"));
    csv.WriteLine("tick,cells,visible,fps_ema,frame_ema_ms,viewport_ms,build_ms,cells_ms,errors");
    foreach (var row in rows) csv.WriteLine(string.Join(",", row));
    using var summary = Create(Path.Combine(dest, "summary.txt"));
    void Report(string line) { Console.WriteLine(line); summary.WriteLine(line); }
    Report($"{profile} · {seconds} с · {rows.Length} отсчётов · тики {rows[0][0]}…{rows[^1][0]} · ошибок {rows[^1][8]}");
    foreach (var (lo, hi) in new[] { (1, 299), (300, 499), (500, int.MaxValue) })
    {
        var group = rows.Where(r => r[2] >= lo && r[2] <= hi).ToArray();
        if (group.Length == 0) continue;
        double Median(int index)
        {
            var values = group.Select(r => r[index]).Order().ToArray();
            return (values[(values.Length - 1) / 2] + values[values.Length / 2]) / 2;
        }
        Report($"Видно {group.Min(r => r[2])}…{group.Max(r => r[2])} из {Median(1)} · n={group.Length} · медианы FPS {Median(3):F1} · кадр {Median(4):F2} мс · область {Median(5):F2} мс · подготовка {Median(6):F2} мс · клетки {Median(7):F2} мс");
    }
    return rows[^1][8] == 0 ? 0 : 1;
}
catch (Exception error)
{
    Console.Error.WriteLine(error.Message);
    return 1;
}

static StreamWriter Create(string path) => new(File.Open(path, FileMode.CreateNew, FileAccess.Write));
