// Read-only. Pass one or more suite output directories, each with its raw runs.
// dotnet run --file scripts/summarize-bench.cs -- benchmarks/baseline-2026-12-20/passive
// With --compare, pass the same sets of cases for each revision (in any order).
using System.Globalization;
using System.Text.Json.Nodes;

CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
try
{
    bool compare = args.FirstOrDefault() == "--compare";
    if (compare) args = args[1..];
    if (args.Length == 0)
        throw new ArgumentException("Укажи каталоги серий vitagene-bench suite.");
    var lines = new List<string>();
    var revisions = new Dictionary<string, HashSet<string>>(StringComparer.Ordinal);
    var baselines = new Dictionary<string, (string File, JsonNode Result)>(StringComparer.Ordinal);
    foreach (var dir in args)
    {
        var summaries = Directory.GetFiles(dir, "*-aggregate.json").Order(StringComparer.Ordinal).ToArray();
        if (summaries.Length == 0)
            throw new InvalidDataException($"В {dir} не найдено ни одной сводки.");
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (var file in summaries)
        {
            var top = Read(file);
            var config = top["config"]!;
            var checks = top["checks"]!;
            var statistics = top["statistics"]!;
            var raw = statistics["raw_runs"]!.AsArray();
            int count = statistics["repeat_count"]!.GetValue<int>();
            if (count != raw.Count || count <= 0)
                throw new InvalidDataException($"Неверное число повторов в {file}.");
            var samples = new List<JsonNode>();
            var signature = Projection(top);
            if (compare)
            {
                string revision = signature["revision"]!.GetValue<string>();
                var key = $"{top["benchmark_id"]}/{config["seed"]}/{config["workers"]}/{config["measured_ticks"]}/{config["warmup_ticks"]}/{config["chunk_size"]}";
                if (!revisions.TryGetValue(revision, out var keys))
                    revisions.Add(revision, keys = new HashSet<string>(StringComparer.Ordinal));
                if (!keys.Add(key))
                    throw new InvalidDataException($"Повтор точки {key} для {revision} в {file}.");
                // A changed dependency lock does not itself change the expected simulation result.
                var result = signature.DeepClone().AsObject();
                result.Remove("revision");
                result["engine"]!.AsObject().Remove("cargo_lock_blake3");
                result["repeats"] = count;
                if (baselines.TryGetValue(key, out var reference) && !JsonNode.DeepEquals(reference.Result, result))
                    throw new InvalidDataException($"Параметры, хеш или счётчики расходятся у {reference.File} и {file}.");
                baselines.TryAdd(key, (file, result));
            }
            var prefix = Path.GetFileName(file)[..^"aggregate.json".Length];
            for (int i = 0; i < count; i++)
            {
                var name = prefix + $"r{i+1}.json";
                if (!seen.Add(name) || raw[i]!["report_file"]!.GetValue<string>() != name)
                    throw new InvalidDataException($"Проверь ссылку {name} в {file}.");
                var sample = Read(Path.Combine(dir, name));
                if (sample["config"]!["repeat_index"]!.GetValue<int>() != i + 1 ||
                    !JsonNode.DeepEquals(signature, Projection(sample)))
                    throw new InvalidDataException($"Параметры или итог {name} расходятся со сводкой.");
                CheckRaw(raw[i]!, sample, name, i + 1);
                samples.Add(sample["metrics"]!);
            }
            double[] Values(string group, string field)
            {
                var values = samples.Select(m => m[group]![field]!.GetValue<double>()).ToArray();
                if (values.Any(value => !double.IsFinite(value) || value < 0))
                    throw new InvalidDataException($"Недопустимое значение {group}.{field} в {file}.");
                return values;
            }
            double Median(string group, string field) => SortedMedian(Values(group, field).Order().ToArray());
            var rates = Values("throughput", "ticks_per_sec");
            double ticks = SortedMedian(rates.Order().ToArray());
            var (low, high) = Interval(rates);
            double mean = rates.Average();
            double cv = count <= 1 || mean == 0 ? 0 :
                100 * Math.Sqrt(rates.Sum(x => (x - mean) * (x - mean)) / (count - 1)) / mean;
            bool Mismatch(string field, double value) =>
                Math.Abs(value - statistics[field]!.GetValue<double>()) > 1e-8;
            if (Mismatch("aggregate_ticks_per_sec_median", ticks) || Mismatch("cv_percent", cv) ||
                Mismatch("ci95_low", low) || Mismatch("ci95_high", high))
                throw new InvalidDataException($"Проверь скорость и доверительный интервал в {file}.");
            string Latency(string field)
            {
                var times = Values("tick_latency_ms", field);
                var (lo, hi) = Interval(times);
                return $"{SortedMedian(times.Order().ToArray()):F3} [{lo:F3}…{hi:F3}]";
            }
            var peak = Median("memory", "rss_peak_bytes") / (1024 * 1024);
            var max = samples.Max(m => m["tick_latency_ms"]!["max"]!.GetValue<double>());
            lines.Add($"| {Path.GetFileName(Path.TrimEndingDirectorySeparator(dir))} | {top["benchmark_id"]} | {config["seed"]} | {config["workers"]} | {config["measured_ticks"]} × {count} | " +
                $"{ticks:F2} [{low:F2}…{high:F2}] | {rates.Min():F2}…{rates.Max():F2} | {cv:F2} | " +
                $"{Latency("p50")} | {Latency("p95")} | {Latency("p99")} | {max:F3} | " +
                $"{Median("throughput", "instructions_per_sec"):F0} | {peak:F2} | {Median("hash", "p50_ms"):F3} | " +
                $"{checks["live_cells_end"]} | {checks["births"]} | {checks["deaths"]} | {checks["mutations"]} | {checks["state_hash"]} |");
        }
        if (!seen.SetEquals(Directory.GetFiles(dir, "*-seed*-w*-r*.json").Select(f => Path.GetFileName(f))))
            throw new InvalidDataException($"В {dir} остались прогоны без сводки.");
    }
    if (compare && (revisions.Count < 2 || revisions.Values.Any(keys => !keys.SetEquals(baselines.Keys))))
        throw new InvalidDataException("Для сравнения нужны одинаковые наборы точек хотя бы двух версий.");
    Console.WriteLine("| Серия | Мир | Seed | Потоки | Тики × повторы | Тик/с [95 %] | Мин…макс | CV % | p50 мс [95 %] | p95 мс [95 %] | p99 мс [95 %] | Макс. мс | Инстр./с | Пик МиБ | Хеш p50 мс | Живы | Рожд. | Смерти | Мутации | Хеш мира |");
    Console.WriteLine("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|");
    foreach (var line in lines) Console.WriteLine(line);
    return 0;
}
catch (Exception ex)
{
    Console.Error.WriteLine(ex.Message);
    return 1;
}

static double SortedMedian(double[] sorted) =>
    (sorted[(sorted.Length - 1) / 2] + sorted[sorted.Length / 2]) / 2;

// Recompute the Rust harness bootstrap independently, also for tick percentiles.
// Resample whole processes in their original order, never individual ticks.
static (double, double) Interval(double[] values)
{
    const int draws = 2_000;
    ulong state = 0x5649_5441_4745_4e45;
    var medians = new double[draws];
    var sample = new double[values.Length];
    for (int i = 0; i < draws; ++i)
    {
        for (int j = 0; j < sample.Length; ++j)
        {
            unchecked
            {
                ulong z = state += 0x9e37_79b9_7f4a_7c15;
                z = (z ^ (z >> 30)) * 0xbf58_476d_1ce4_e5b9;
                z = (z ^ (z >> 27)) * 0x94d0_49bb_1331_11eb;
                sample[j] = values[(z ^ (z >> 31)) % (ulong)values.Length];
            }
        }
        Array.Sort(sample);
        medians[i] = SortedMedian(sample);
    }
    Array.Sort(medians);
    return (medians[draws / 40 - 1], medians[39 * draws / 40 - 1]);
}

static JsonNode Read(string path)
{
    var report = JsonNode.Parse(File.ReadAllText(path))!;
    if (report["schema"]?.GetValue<string>() != "vitagene.bench-report" ||
        report["schema_version"]?.GetValue<int>() != 1 ||
        report["status"]?.GetValue<string>() != "ok" ||
        report["checks"]?["audit_balanced"]?.GetValue<bool>() != true ||
        report["config"]?["measured_ticks"]?.GetValue<int>() is not > 0 ||
        report["metrics"]?["tick_latency_ms"]?["count"]?.GetValue<int>() != report["config"]?["measured_ticks"]?.GetValue<int>())
        throw new InvalidDataException($"Неверная схема, число тиков или баланс в {path}.");
    var checks = report["checks"]!;
    string worker = report["config"]!["workers"]!.GetValue<int>().ToString();
    var hash = checks["state_hash"]!.GetValue<string>();
    if (hash.Length != 64 || !hash.All(Uri.IsHexDigit) ||
        hash != checks["determinism"]!["workers_hashes"]![worker]!.GetValue<string>() ||
        checked(checks["live_cells_start"]!.GetValue<ulong>() + checks["births"]!.GetValue<ulong>()) !=
        checked(checks["live_cells_end"]!.GetValue<ulong>() + checks["deaths"]!.GetValue<ulong>()))
        throw new InvalidDataException($"Хеш или численность расходятся в {path}.");
    return report;
}

static void CheckRaw(JsonNode row, JsonNode report, string name, int index)
{
    var checks = report["checks"]!;
    var throughput = report["metrics"]!["throughput"]!;
    var latency = report["metrics"]!["tick_latency_ms"]!;
    var single = report["statistics"]!["raw_runs"]!.AsArray().Single()!;
    if (row["run_index"]!.GetValue<int>() != index || row["balanced"]!.GetValue<bool>() != true ||
        row["status"]!.GetValue<string>() != "ok" || !JsonNode.DeepEquals(row["state_hash"], checks["state_hash"]))
        throw new InvalidDataException($"Неверный номер, состояние или хеш в сводке для {name}.");
    foreach (string field in new[] { "live_cells_start", "live_cells_end", "births", "deaths", "mutations", "vm_instructions" })
        if (row[field]!.GetValue<ulong>() != checks[field]!.GetValue<ulong>())
            throw new InvalidDataException($"Счётчик {field} расходится со сводкой для {name}.");
    // The Rust suite reads and reserializes doubles in the aggregate.
    void Match(string field, JsonNode? value)
    {
        double x = row[field]!.GetValue<double>(), y = value!.GetValue<double>();
        if (!double.IsFinite(x) || !double.IsFinite(y) || x < 0 || y < 0 ||
            Math.Abs(x - y) > Math.Max(1, Math.Abs(y)) * 1e-12)
            throw new InvalidDataException($"Поле {field} расходится со сводкой для {name}.");
    }
    Match("wall_secs", single["wall_secs"]);
    Match("live_cells_mean", checks["live_cells_mean"]);
    Match("ticks_per_sec", throughput["ticks_per_sec"]);
    Match("ns_per_tick", throughput["ns_per_tick"]);
    foreach (string field in new[] { "p50", "p95", "p99", "max" })
        Match($"tick_{field}_ms", latency[field]);
}

static JsonNode Projection(JsonNode report)
{
    var config = report["config"]!.DeepClone().AsObject();
    config.Remove("repeat_index");
    return new JsonObject
    {
        ["benchmark_id"] = report["benchmark_id"]!.DeepClone(),
        ["config"] = config, ["engine"] = report["engine"]!.DeepClone(),
        ["checks"] = report["checks"]!.DeepClone(),
        ["revision"] = report["artifacts"]!["notes"]!.AsArray()
            .Single(note => note!.GetValue<string>().StartsWith("git_commit=", StringComparison.Ordinal))!.DeepClone()
    };
}
