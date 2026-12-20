// dotnet run --file scripts/measure-paged-checkpoints.cs -- <scheduler-lib-test-executable>
// Each fixture runs in a fresh process. Peak includes setup and verification.
using System.Diagnostics;

if (args.Length != 1 || !File.Exists(args[0]) ||
    !Path.GetFileName(args[0]).StartsWith("vitagene_scheduler-", StringComparison.Ordinal))
{
    Console.Error.WriteLine("Укажите путь к тестовому исполняемому файлу vitagene_scheduler из вывода cargo test --lib --no-run.");
    return 2;
}
var failed = false;
foreach (var name in new[] { "paged_split_chain", "paged_maximum_field", "paged_instruction_history" })
{
    var start = new ProcessStartInfo(Path.GetFullPath(args[0]))
    {
        UseShellExecute = false,
        RedirectStandardOutput = true,
        CreateNoWindow = true,
        ArgumentList = { $"snapshot_size_tests::{name}", "--ignored", "--nocapture", "--test-threads=1" }
    };
    using var process = Process.Start(start) ?? throw new InvalidOperationException("Не удалось запустить тест.");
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
    var result = await output;
    Console.Write(result);
    Console.WriteLine($"{name} peak_working_set_bytes={peak}");
    if (process.ExitCode != 0 || !result.Contains("1 passed; 0 failed", StringComparison.Ordinal) || peak == 0)
        failed = true;
}
return failed ? 1 : 0;
