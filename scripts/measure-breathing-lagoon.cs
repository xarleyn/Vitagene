// dotnet run --file scripts/measure-breathing-lagoon.cs -- target/release/vitagene-headless.exe
// The measured child includes genesis, the gas monitor and the final audit.
using System.Diagnostics;
using System.Globalization;
using System.Text.Json;

const string scenario = "assets/scenarios/breathing_lagoon.json";
const int ticks = 300;
if (args.Length != 1 || !File.Exists(args[0]) ||
    !Path.GetFileNameWithoutExtension(args[0]).Equals("vitagene-headless", StringComparison.OrdinalIgnoreCase) ||
    !File.Exists(scenario))
{
    Console.Error.WriteLine("Запустите из корня Vitagene с путём к собранному vitagene-headless.");
    return 2;
}

CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
string? reference = null;
for (int run = 1; run <= 3; run++)
{
    var start = new ProcessStartInfo(Path.GetFullPath(args[0]))
    {
        UseShellExecute = false,
        CreateNoWindow = true,
        RedirectStandardOutput = true,
        ArgumentList = { "--scenario", scenario, "--width", "512", "--height", "512", "--seed", "42",
            "--ticks", ticks.ToString(), "--summary-every", "60", "--report-json", "-" }
    };
    using var process = Process.Start(start) ?? throw new InvalidOperationException("Не удалось запустить мир.");
    var output = process.StandardOutput.ReadToEndAsync();
    long peak = 0;
    while (!process.WaitForExit(10))
    {
        try
        {
            process.Refresh();
            peak = Math.Max(peak, process.PeakWorkingSet64);
        }
        catch (InvalidOperationException) when (process.HasExited) { break; }
    }
    var text = await output;
    var first = text.IndexOf("\n{", StringComparison.Ordinal);
    if (process.ExitCode != 0 || peak == 0 || first < 0 ||
        text.Split('\n').Count(line => line.StartsWith("gas: scope=world ", StringComparison.Ordinal)) != ticks / 60)
    {
        Console.Error.WriteLine($"Ошибка запуска или неполный отчёт по газам в прогоне {run}.");
        return 1;
    }
    using var json = JsonDocument.Parse(text.AsMemory(first + 1));
    var root = json.RootElement;
    var hash = root.GetProperty("state_hash").GetString();
    reference ??= hash;
    if (string.IsNullOrEmpty(hash) || hash != reference || !root.GetProperty("audit").GetProperty("balanced").GetBoolean() ||
        root.GetProperty("ticks").GetInt32() != ticks)
    {
        Console.Error.WriteLine("Результат не совпал с первым прогоном или нарушен баланс.");
        return 1;
    }
    var ms = root.GetProperty("runtime").GetProperty("elapsed_ms").GetInt64();
    Console.WriteLine($"run={run} elapsed_ms={ms} ms_per_tick={(double)ms/ticks:F3} peak_bytes={peak} hash={hash}");
}
return 0;
