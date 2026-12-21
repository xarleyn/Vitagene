# Интерфейс GPUI

Применяй [общие правила](../../AGENTS.md), [ADR-0028](../../docs/adr/0028-workspace-domain-layout.md)
и [спецификацию интерфейса](../../docs/06-interface-gpui.md).
GPUI разрешён в этом слое и в `apps/desktop`. Мир получает команды через
приложение. Виджеты читают неизменяемые снимки.

| Каталог | Разрешённые внутренние зависимости |
| --- | --- |
| [kit](kit/AGENTS.md) | Нет, только общие компоненты и токены |
| phenotype | `runtime/render` |
| editor | `ui/kit`, `sim/genome`, `sim/genome-editor` |
| leaderboard | `ui/kit`, `ui/phenotype`, `runtime/analytics`, `runtime/protocol`, `runtime/render` |

После изменения графа проверь матрицу из корня командой
`dotnet run --file scripts/check-workspace-layout.cs`.
