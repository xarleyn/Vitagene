#:property PublishAot=false
// Project-local Vitagene observer. Run from the repository root with .NET 10+.
using System.Diagnostics;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;

Console.OutputEncoding = new UTF8Encoding(false);
using var stop = new CancellationTokenSource();
Console.CancelKeyPress += (_, e) => { e.Cancel = true; stop.Cancel(); };
try
{
    var mode = args.FirstOrDefault();
    if (args is not ["check" or "observe" or "watch"] &&
        !(args is ["compare", var candidate] && Biology.Variants.Contains(candidate)))
    {
        Console.Error.WriteLine("dotnet run --file scripts/biologist.cs -- check | observe | watch | compare diversity|space|daylight");
        return 2;
    }
    var folder = mode == "check" ? Path.Combine("target", "tmp", $"bio-{Environment.ProcessId}") : "out/biologist";
    var lab = new Biology(Path.GetFullPath(folder), stop.Token);
    if (mode == "check") lab.Check();
    else if (mode == "compare") lab.Compare(args[1]);
    else lab.Monitor(mode == "watch");
    return 0;
}
catch (OperationCanceledException) when (stop.IsCancellationRequested) { return 0; }
catch (Exception error) { Console.Error.WriteLine(error.Message); return 1; }

sealed class Biology
{
    public static readonly string[] Variants = ["diversity", "space", "daylight"];
    readonly string root;
    readonly CancellationToken token;
    readonly JsonNode lagoon;
    readonly string mcp;
    readonly Queue<DateTime> calls = new();
    readonly Dictionary<string, object> experiments = new();
    readonly HashSet<string> tried = new();
    readonly JsonSerializerOptions json = new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    public Biology(string root, CancellationToken token)
    {
        this.root = root;
        this.token = token;
        mcp = Path.GetFullPath("target/release/vitagene-mcp" + (OperatingSystem.IsWindows() ? ".exe" : ""));
        if (!File.Exists(mcp)) throw new FileNotFoundException("Сначала выполни cargo build --release -p vitagene-mcp");
        lagoon = JsonNode.Parse(File.ReadAllText("assets/scenarios/open_lagoon.json"))!;
        if (Number(lagoon, "max_cells") != 2048 || Number(lagoon, "mutation_rate_ppm") != 20000 ||
            Number(lagoon["light_cycle"]!, "on_ticks") != 480 || Number(lagoon["light_cycle"]!, "period_ticks") != 600)
            throw new InvalidDataException("Параметры Лагуны изменились. Сверь варианты опыта с vitagene-trials.");
        Directory.CreateDirectory(root);
    }

    static long Number(JsonNode o, string key) => o[key]!.GetValue<long>();
    static string Text(JsonNode o, string key) => o[key]!.GetValue<string>();
    static JsonNode Data(JsonNode reply) => reply["data"]!;
    static bool Desktop(JsonNode summary) => Text(Data(summary)["world_meta"]!, "source") == "desktop";
    static string Identity(JsonNode reply) => $"{reply["world_id"]}/{reply["snapshot"]!["world_epoch"]}/{reply["snapshot"]!["branch_id"]}";
    string Encode(object value) => JsonSerializer.Serialize(value, json);
    void Record(string kind, object value)
    {
        string entry = Encode(new { utc = DateTime.UtcNow, kind, value });
        File.AppendAllText(Path.Combine(root, "journal.jsonl"), entry + "\n");
        if (kind is "skipped" or "incomplete")
            Console.Error.WriteLine($"Не удалось завершить анализ. Подробности в {Path.Combine(root, "journal.jsonl")}");
    }

    void Publish(string name, object value)
    {
        string path = Path.Combine(root, name + ".json");
        string temp = path + "." + Environment.ProcessId + ".tmp";
        File.WriteAllText(temp, Encode(value));
        File.Move(temp, path, true);
    }

    static long Subscribe(Mcp client, bool test = false)
    {
        var spec = new
        {
            name = "biologist",
            events = test ? new[] { "state_changed" } :
                ["extinction", "world_change", "event_gap", "error", "horizontal_transfer", "crossover"],
            thresholds = new[] {
                new { metric = "cells", op = "<", threshold = 64, cooldown_ticks = 600 },
                new { metric = "cells", op = ">", threshold = 1900, cooldown_ticks = 600 },
                new { metric = "bonds", op = "<", threshold = 8, cooldown_ticks = 600 }
            },
            max_queue = 512, notifications = false, emit_initial = false
        };
        return Number(Data(client.Call("subscribe_events", spec)), "subscription_id");
    }

    static JsonNode Wait(Mcp client, long id, long cursor, int timeout) =>
        Data(client.Call("wait_events", new { subscription_id = id, after_sequence = cursor, limit = 64, timeout_ms = timeout }));

    static void Advance(Mcp client, int ticks)
    {
        var step = Data(client.Call("step_world", new { ticks }))["step"]!;
        if (Number(step, "completed_count") != ticks) throw new InvalidDataException("Неполный шаг симуляции.");
    }

    record Sample(long tick, long cells, long unique, double effective, long largest);
    record Cycle(long tick, long cells, long bonds, Sample? analytics);
    record Run(List<Cycle> series, string state_hash);

    static Sample? Analytics(Mcp client, JsonNode summary)
    {
        long tick = Number(Data(summary), "tick");
        JsonNode reply;
        try
        {
            reply = client.Call("get_analytics", new { from_tick = Math.Max(0, tick - 119), to_tick = tick, max_samples = 120 });
        }
        catch (McpException e) when (e.Code is "Unavailable" or "NotFound" ||
            (Desktop(summary) && e.Code == "StaleSnapshot")) { return null; }
        if (Identity(reply) != Identity(summary)) throw new McpException("StaleSnapshot", "Смена мира при чтении аналитики.");
        var sample = Data(reply)["samples"]!.AsArray().LastOrDefault();
        if (sample == null || Number(sample, "tick") > tick) return null;
        return new Sample(Number(sample, "tick"), Number(sample, "cell_count"), Number(sample, "unique_genomes"),
            Number(sample, "effective_genomes_q16_16") / 65536.0, Number(sample, "largest_organism_size"));
    }

    Run Arm(Mcp lab, string action, int seed, int cycles)
    {
        var scenario = lagoon.DeepClone();
        scenario["seed"] = seed;
        switch (action)
        {
            case "daylight": scenario["light_cycle"]!["on_ticks"] = 510; break;
            case "space": scenario["max_cells"] = 3072; break;
            case "diversity": scenario["mutation_rate_ppm"] = 30000; break;
            case "control": break;
            default: throw new InvalidDataException("Неизвестный вариант.");
        }
        lab.Call("reset_world", new { scenario_json = scenario.ToJsonString(), seed });
        var series = new List<Cycle>();
        for (int i = 1; i <= cycles; i++)
        {
            // Keep each request within the gateway's five-second work budget.
            for (int step = 0; step < 600; step += 60) Advance(lab, 60);
            var summary = lab.Call("get_world_summary");
            var data = Data(summary);
            if (Number(data, "tick") != i * 600 || Number(data["world_meta"]!, "seed") != seed || Desktop(summary))
                throw new InvalidDataException("Не совпали источник, seed или тик опыта.");
            var sample = Analytics(lab, summary);
            if (sample?.tick != i * 600 || sample.cells != Number(data, "cell_count"))
                throw new InvalidDataException("Срез опыта не совпал с тиком или численностью.");
            series.Add(new Cycle(i * 600, sample.cells, Number(data, "bond_count"), sample));
        }
        return new Run(series, Text(Data(lab.Call("get_state_hash")), "state_hash"));
    }

    public void Compare(string action, bool quick = false)
    {
        using var lab = new Mcp(mcp, root, token, follow: false);
        var pairs = new List<object>();
        int cycles = quick ? 1 : 3;
        foreach (int seed in quick ? new[] { 42 } : [42, 43, 44])
        {
            var control = Arm(lab, "control", seed, cycles);
            var variant = Arm(lab, action, seed, cycles);
            Cycle a = control.series[^1], b = variant.series[^1];
            Console.WriteLine($"Опыт {action}, seed {seed}, тик {a.tick}. Контроль → вариант. " +
                $"Клетки {a.cells} → {b.cells}, связи {a.bonds} → {b.bonds}, " +
                $"эффективное число геномов {a.analytics!.effective:F2} → {b.analytics!.effective:F2}.");
            pairs.Add(new { seed, control, variant });
        }
        var result = new { scenario = "open_lagoon", schema = Number(lagoon, "schema_version"),
            ruleset = Number(lagoon, "ruleset_version"), action, cycles, pairs };
        experiments[action] = result;
        Publish(action, result);
        Record("trial", result);
    }

    static string OpenCode()
    {
        foreach (var dir in (Environment.GetEnvironmentVariable("PATH") ?? "").Split(Path.PathSeparator))
        {
            if (!Path.IsPathFullyQualified(dir)) continue;
            foreach (var file in OperatingSystem.IsWindows()
                ? new[] { "opencode.exe", "node_modules/@opencode/cli/bin/opencode.exe" } : ["opencode"])
            {
                var path = Path.Combine(dir, file);
                if (File.Exists(path)) return path;
            }
        }
        throw new FileNotFoundException("OpenCode отсутствует в PATH.");
    }

    static JsonNode ParseDecision(string output, string[] allowed)
    {
        var line = output.Split('\n', StringSplitOptions.TrimEntries)
            .Single(s => s.StartsWith('{') && s.EndsWith('}'));
        var decision = JsonNode.Parse(line)!.AsObject();
        if (decision.Count != 4 || !allowed.Contains(Text(decision, "action")) ||
            new[] { "finding", "hypothesis", "recommendation" }.Any(k => Text(decision, k).Length is 0 or > 1000))
            throw new InvalidDataException("Ответ биолога не соответствует формату.");
        return decision;
    }

    JsonNode Ask(string exe, object packet, string[] allowed)
    {
        var start = Mcp.Start(exe);
        foreach (var arg in new[] { "run", "--standalone", "--archived", "--agent", "biologist", "--title", "Vitagene · Биолог" })
            start.ArgumentList.Add(arg);
        // Even a mistaken tool call in the archived session cannot reach the UI.
        start.Environment["VITAGENE_MCP_DIR"] = Path.Combine(root, "isolated");
        start.ArgumentList.Add("VITAGENE_WATCH_V1 " + Encode(packet));
        using var p = Process.Start(start)!;
        try
        {
            var output = p.StandardOutput.ReadToEndAsync(token);
            p.StandardInput.Close();
            p.WaitForExitAsync(token).WaitAsync(TimeSpan.FromMinutes(3), token).GetAwaiter().GetResult();
            if (p.ExitCode != 0) throw new InvalidDataException("OpenCode завершился с ошибкой.");
            return ParseDecision(output.GetAwaiter().GetResult(), allowed);
        }
        finally { if (!p.HasExited) p.Kill(entireProcessTree: true); }
    }

    bool Ready(DateTime now)
    {
        while (calls.TryPeek(out var oldest) && now - oldest >= TimeSpan.FromHours(1)) calls.Dequeue();
        return calls.Count < 6 && (calls.Count == 0 || now - calls.Last() >= TimeSpan.FromMinutes(1));
    }

    public void Monitor(bool watch)
    {
        using var lease = File.Open(Path.Combine(root, "watch.lock"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
        string? exe = watch ? OpenCode() : null;
        using var client = new Mcp(mcp, root, token, follow: true);
        bool initialized = false;
        while (!token.IsCancellationRequested)
        {
            try
            {
                var summary = client.Call("get_world_summary");
                if (!Desktop(summary) && !initialized)
                {
                    if (Text(Data(summary)["world_meta"]!, "source") != "scenario:inline-json")
                        client.Call("reset_world", new { scenario_json = lagoon.ToJsonString(), seed = 42 });
                    summary = client.Call("get_world_summary");
                    initialized = !Desktop(summary);
                }
                // This session belongs solely to this watcher. Retire its abandoned cursors.
                foreach (var sub in Data(client.Call("list_event_subscriptions"))["subscriptions"]!.AsArray())
                    client.Call("unsubscribe_events", new { subscription_id = Number(sub!, "subscription_id") });
                Follow(client, summary, exe);
            }
            catch (McpException e) when (e.Code is "StaleSnapshot" or "Busy" or "NotFound" or "QuotaExceeded" or "Timeout")
            {
                Console.Error.WriteLine($"Повторное подключение к миру ({e.Code})");
                token.WaitHandle.WaitOne(1500);
            }
        }
    }

    void Follow(Mcp client, JsonNode first, string? exe, int? samples = null)
    {
        bool desktop = Desktop(first);
        string identity = Identity(first);
        long id = Subscribe(client), cursor = 0, reviewed = Number(Data(first), "tick");
        var signals = new Dictionary<string, int> { ["connected"] = 1 };
        object? previous = null;
        for (int iteration = 0; !token.IsCancellationRequested; iteration++)
        {
            var summary = client.Call("get_world_summary");
            if (Desktop(summary) != desktop || Identity(summary) != identity) return;
            var data = Data(summary);
            long tick = Number(data, "tick"), cells = Number(data, "cell_count");
            if (tick >= reviewed + 3600) signals["review"] = 1;
            if (signals.ContainsKey("world_change")) return;
            if (signals.ContainsKey("event_gap")) previous = null;
            var current = new {
                utc = DateTime.UtcNow, source = desktop ? "desktop" : "headless", identity, tick,
                seed = Number(data["world_meta"]!, "seed"), state = Text(data, "state"), cells,
                bonds = Number(data, "bond_count"), depth = Number(data, "max_birth_depth"),
                analytics = Analytics(client, summary)
            };
            Publish("current", current);
            if (iteration == 0) Console.WriteLine($"Наблюдаю за миром {current.source}, тик {tick}, клеток {cells}.");
            if (signals.Count != 0 && (exe == null || Ready(DateTime.UtcNow)))
            {
                string[] available = ["observe", .. Variants.Where(v => !tried.Contains(v))];
                var packet = new { current, previous, signals, available, experiments };
                Record("wake", new { current, signals });
                Console.WriteLine($"Тик {tick}. Клеток {cells}, связей {current.bonds}. События {string.Join(", ", signals.Keys)}.");
                previous = current;
                reviewed = tick;
                string action = "observe";
                if (exe != null)
                {
                    calls.Enqueue(DateTime.UtcNow);
                    try
                    {
                        var decision = Ask(exe, packet, available);
                        action = Text(decision, "action");
                        Record("decision", decision);
                        Publish("decision", new { current, decision });
                        Console.WriteLine($"{decision["finding"]}\n{decision["hypothesis"]}\n{decision["recommendation"]}");
                    }
                    catch (Exception e) when (!token.IsCancellationRequested)
                    {
                        Record("skipped", new { reason = e.GetType().Name });
                    }
                }
                signals.Clear();
                if (action != "observe")
                {
                    tried.Add(action);
                    try { Compare(action); signals["trial_complete"] = 1; }
                    catch (Exception e) when (!token.IsCancellationRequested)
                    { Record("incomplete", new { action, reason = e.GetType().Name }); }
                }
            }
            if (iteration + 1 == samples) return;
            // Only our private, paused lab advances in batches. The UI owns its clock.
            if (!desktop && cells > 0) Advance(client, 60);
            try
            {
                var page = Wait(client, id, cursor, desktop ? 5000 : 1000);
                for (int n = 0; n < 8; n++)
                {
                    foreach (var ev in page["events"]!.AsArray())
                    {
                        string kind = Text(ev!, "kind");
                        if (kind is "population_above" or "population_below")
                            kind += "_" + Text(ev!["payload"]!, "metric");
                        signals[kind] = signals.GetValueOrDefault(kind) + 1;
                    }
                    cursor = Number(page, "next_cursor");
                    if (!page["has_more"]!.GetValue<bool>() || n == 7) break;
                    page = Data(client.Call("poll_events", new { subscription_id = id, after_sequence = cursor, limit = 64 }));
                }
            }
            catch (McpException e) when (e.RetryAfter is long resume)
            {
                cursor = resume;
                signals["event_gap"] = 1;
            }
        }
    }

    public void Check()
    {
        using var client = new Mcp(mcp, root, token, follow: true, isolated: true);
        if (Desktop(client.Call("get_world_summary"))) throw new InvalidDataException("Нарушена изоляция проверки.");
        client.Call("reset_world", new { scenario_json = lagoon.ToJsonString(), seed = 42 });
        var first = client.Call("get_world_summary");
        if (Number(Data(first), "cell_count") != 128) throw new InvalidDataException("Неверная расстановка.");
        long id = Subscribe(client, test: true);
        if (Number(Wait(client, id, 0, 100), "returned") != 0) throw new InvalidDataException("Ложное пробуждение.");
        Advance(client, 1);
        var page = Wait(client, id, 0, 1000);
        if (Number(page, "returned") == 0 || Number(Wait(client, id, Number(page, "next_cursor"), 100), "returned") != 0)
            throw new InvalidDataException("Нарушена доставка события.");
        client.Call("unsubscribe_events", new { subscription_id = id });
        if (Data(client.Call("list_event_subscriptions"))["subscriptions"]!.AsArray().Count != 0)
            throw new InvalidDataException("Подписка не снята.");
        var now = DateTime.UtcNow;
        for (int n = 0; n < 6; n++) calls.Enqueue(now.AddMinutes(n));
        if (Ready(now.AddMinutes(6)) || !Ready(now.AddHours(1))) throw new InvalidDataException("Лимит пробуждений.");
        try { ParseDecision("""{"action":"reset_world","finding":"x","hypothesis":"y","recommendation":"z"}""", ["observe"]); throw new Exception("Пропущено недопустимое действие."); }
        catch (InvalidDataException) { }
        ParseDecision("""{"action":"observe","finding":"x","hypothesis":"y","recommendation":"z"}""", ["observe"]);
        client.Call("reset_world", new { scenario_json = lagoon.ToJsonString(), seed = 42 });
        Follow(client, client.Call("get_world_summary"), null, samples: 2);
        var current = JsonNode.Parse(File.ReadAllText(Path.Combine(root, "current.json")))!;
        if (Number(current, "tick") != 60 || Text(current, "source") != "headless")
            throw new InvalidDataException("Сбой наблюдения за частным миром.");
        Compare("diversity", quick: true);
        Console.WriteLine("Проверены ожидание без модели, доставка, курсор, лимиты, отбор действий и парный опыт.");
    }
}

sealed class McpException(string code, string message, long? retry = null) : Exception($"{code} — {message}")
{
    public string Code => code;
    public long? RetryAfter => retry;
}

sealed class Mcp : IDisposable
{
    readonly Process process;
    readonly CancellationToken token;
    int serial;
    public static ProcessStartInfo Start(string exe) => new(exe) {
        UseShellExecute = false, RedirectStandardInput = true, RedirectStandardOutput = true, CreateNoWindow = true,
        StandardInputEncoding = new UTF8Encoding(false), StandardOutputEncoding = Encoding.UTF8
    };

    public Mcp(string exe, string root, CancellationToken token, bool follow, bool isolated = false)
    {
        this.token = token;
        var start = Start(exe);
        foreach (string arg in new[] { "--control", "--principal", "vitagene-biologist", "--data-dir", Path.Combine(root, "lab") })
            start.ArgumentList.Add(arg);
        if (follow) start.ArgumentList.Add("--prefer-desktop");
        if (isolated) start.Environment["VITAGENE_MCP_DIR"] = Path.Combine(root, "isolated");
        process = Process.Start(start)!;
        try
        {
            Rpc("initialize", new { protocolVersion = "2025-11-25", capabilities = new {}, clientInfo = new { name = "vitagene-biologist", version = "1" } });
            process.StandardInput.WriteLine("""{"jsonrpc":"2.0","method":"notifications/initialized"}""");
        }
        catch { Dispose(); throw; }
    }

    JsonNode Rpc(string method, object parameters)
    {
        token.ThrowIfCancellationRequested();
        process.StandardInput.WriteLine(JsonSerializer.Serialize(new { jsonrpc = "2.0", id = ++serial, method, @params = parameters }));
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(60));
        while (true)
        {
            var line = process.StandardOutput.ReadLineAsync(timeout.Token).AsTask().GetAwaiter().GetResult()
                ?? throw new IOException("Соединение с MCP закрыто.");
            var reply = JsonNode.Parse(line)!;
            if (reply["id"]?.GetValue<int>() != serial) continue;
            return reply["result"] ?? throw new InvalidDataException($"MCP {method} — {reply["error"]?["message"]}");
        }
    }

    public JsonNode Call(string name, object? args = null)
    {
        var reply = Rpc("tools/call", new { name, arguments = args ?? new {} })["structuredContent"]
            ?? throw new InvalidDataException($"Нет структурированного ответа {name}.");
        if (reply["ok"]?.GetValue<bool>() == true) return reply;
        var error = reply["error"]!;
        throw new McpException(error["code"]!.ToString(), $"{name} — {error["message"]}", error["retry_after_sequence"]?.GetValue<long>());
    }

    public void Dispose()
    {
        try
        {
            if (process.HasExited) return;
            process.StandardInput.Close();
            if (!process.WaitForExit(2000)) process.Kill(entireProcessTree: true);
        }
        finally { process.Dispose(); }
    }
}
