// Windows, from the workspace root. Requires a built desktop binary.
// dotnet run --file scripts/measure-desktop.cs -- --profile release --tag baseline-release --seconds 60
// dotnet run --file scripts/measure-desktop.cs -- --summarize baseline-release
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
    var summarize = args is ["--summarize", _];
    for (var i = 0; i < args.Length; i++)
    {
        switch (args[i])
        {
            case "--profile" when i + 1 < args.Length: profile = args[++i]; break;
            case "--tag" when i + 1 < args.Length: tag = args[++i]; break;
            case "--summarize" when summarize: tag = args[++i]; break;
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
    if (summarize) return Summarize(dest, tag, false);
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
    start.Environment["VITAGENE_FRAME_TIMINGS"] = "1";
    var path = Path.Combine(dest, "desktop.log");
    using (var log = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.Read))
    using (var process = Process.Start(start) ?? throw new Exception("Приложение не запустилось"))
    {
        var copying = process.StandardError.BaseStream.CopyToAsync(log);
        Console.WriteLine($"PID {process.Id} · {File.GetLastWriteTimeUtc(exe):O}");
        if (process.WaitForExit(seconds * 1000))
        {
            await copying;
            throw new Exception($"Приложение завершилось раньше времени с кодом {process.ExitCode}, см. {path}");
        }
        process.Refresh();
        if (!process.CloseMainWindow() || !process.WaitForExit(15000))
            throw new Exception($"Не удалось закрыть своё окно PID {process.Id}");
        await copying;
        if (process.ExitCode != 0) throw new Exception($"Код завершения {process.ExitCode}, см. {path}");
    }

    return Summarize(dest, $"{profile} · {seconds} с", true);
}
catch (Exception error)
{
    Console.Error.WriteLine(error.Message);
    return 1;
}

static int Summarize(string dest, string label, bool write)
{
    var path = Path.Combine(dest, "desktop.log");
    var info = new FileInfo(path);
    if (!info.Exists || info.Length is <= 0 or > 128 * 1024 * 1024)
        throw new IOException($"Журнал отсутствует, пуст или больше 128 МиБ. Проверь {path}");

    // The standard logger samples every 90 frames. Only fps and frame_ms are smoothed.
    var pattern = new Regex(@" simbridge .* speed=1/1 tick=(\d+).*? cells=(\d+).*? visible=(\d+).*? fps=([\d.]+) frame_ms=([\d.]+) viewport_cpu_ms=([\d.]+).*?\[build=([\d.]+).*? cells=([\d.]+)\].*? notices_errors=(\d+)");
    var lines = File.ReadLines(path).Where(line => line.Contains(" simbridge ") && pattern.IsMatch(line)).ToArray();
    var rows = lines.Select(line => pattern.Match(line))
        .Select(m => m.Groups.Cast<Group>().Skip(1).Select(g => double.Parse(g.Value)).ToArray())
        .Where(r => r[3] > 0 && r[2] > 0).ToArray();
    if (rows.Length == 0) throw new Exception($"Нет отсчётов при работающей симуляции ×1, см. {path}");
    using var csv = write ? Create(Path.Combine(dest, "samples.csv")) : null;
    csv?.WriteLine("tick,cells,visible,fps_ema,frame_ema_ms,viewport_ms,build_ms,cells_ms,errors");
    foreach (var row in rows) csv?.WriteLine(string.Join(",", row));
    using var summary = write ? Create(Path.Combine(dest, "summary.txt")) : null;
    void Report(string line) { Console.WriteLine(line); summary?.WriteLine(line); }
    string Counter(string name)
    {
        var m = Regex.Match(lines[^1], $@"\b{name}=(\d+)\b");
        return m.Success ? m.Groups[1].Value : "н/д";
    }
    Report($"{label} · {rows.Length} отсчётов · тики {rows[0][0]}…{rows[^1][0]} · ошибок {rows[^1][8]}");
    Report($"Последний отсчёт · доставлено {Counter("delivered")} · разрывов {Counter("gaps")} · объединено {Counter("coalesced")} · устарело {Counter("stale")} · перезаписано в хосте {Counter("host_overwritten")} · ошибок подготовки {Counter("host_failed")}");
    var buckets = new[] { (1, 299), (300, 499), (500, int.MaxValue) };
    foreach (var (lo, hi) in buckets)
    {
        var group = rows.Where(r => r[2] >= lo && r[2] <= hi).ToArray();
        if (group.Length == 0) continue;
        double Median(int index)
        {
            var values = group.Select(r => r[index]).Order().ToArray();
            return (values[(values.Length - 1) / 2] + values[values.Length / 2]) / 2;
        }
        Report($"Видно {group.Min(r => r[2])}…{group.Max(r => r[2])} · живых {group.Min(r => r[1])}…{group.Max(r => r[1])} · n={group.Length} · сглаженный FPS мин. {group.Min(r => r[3]):F1}, медиана {Median(3):F1} · кадр {Median(4):F2} мс · область {Median(5):F2} мс · подготовка {Median(6):F2} мс · клетки {Median(7):F2} мс");
    }

    // Unsmooth elapsed time between consecutive GPUI animation callbacks at 1x, not presentation timestamps.
    const string prefix = "[vitagene-desktop] pacing_v1 ";
    var frames = File.ReadLines(path).Where(line => line.StartsWith(prefix, StringComparison.Ordinal))
        .Select(line => line[prefix.Length..].Split(',').Select(s => long.Parse(s, NumberStyles.None)).ToArray())
        .ToArray();
    if (frames.Any(r => r.Length != 6 || r[0] == 0 || r[2] > r[1]))
        throw new InvalidDataException("Некорректная запись интервала кадра");
    if (frames.Length > 0)
    {
        using var timings = write ? Create(Path.Combine(dest, "frames.csv")) : null;
        timings?.WriteLine("interval_us,total_cells,visible,viewport_us,build_us,cells_us");
        foreach (var row in frames) timings?.WriteLine(string.Join(",", row));
        foreach (var (lo, hi) in buckets)
        {
            var group = frames.Where(r => r[2] >= lo && r[2] <= hi).ToArray();
            if (group.Length == 0) continue;
            var dt = group.Select(r => r[0]).Order().ToArray();
            double Quantile(double p) => dt[(int)Math.Ceiling(p * dt.Length) - 1] / 1000.0;
            var meanHz = 1_000_000.0 / dt.Average();
            Report($"Интервалы GPUI · видно {group.Min(r => r[2])}…{group.Max(r => r[2])} · n={dt.Length} · средняя частота {meanHz:F1} Гц · p50 {Quantile(.50):F2} · p95 {Quantile(.95):F2} · p99 {Quantile(.99):F2} · максимум {Quantile(1):F2} мс · >1/30 с {dt.Count(us => us > 1_000_000 / 30)} · >1/60 с {dt.Count(us => us > 1_000_000 / 60)}");
        }
    }
    else if (write) throw new InvalidDataException("Нет интервалов GPUI. Пересобери приложение с поддержкой VITAGENE_FRAME_TIMINGS.");
    return rows[^1][8] == 0 && Counter("host_failed") is "0" or "н/д" ? 0 : 1;
}

static StreamWriter Create(string path) => new(File.Open(path, FileMode.CreateNew, FileAccess.Write));
