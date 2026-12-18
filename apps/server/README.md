# vitagene-server (опционально, вне MVP)

**Статус:** заглушка вне Cargo workspace, не входит в этапы 0–8.

Минимальный ASP.NET Core (`net10.0`) сервис с `GET /health`. В будущем — тонкая
обёртка для удалённого доступа к экспериментам и метаданным поверх
`vitagene-protocol`/CLI; ядро симуляции остаётся на Rust и не зависит от сервера.

```sh
dotnet build apps/server/Vitagene.Server.csproj
dotnet run --project apps/server/Vitagene.Server.csproj
```

Решение об опциональности — [ADR-0001](../../docs/adr/0001-gpui-as-visual-shell.md).
