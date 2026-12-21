# vitagene-ui-phenotype

**Слой:** L5 (GPUI presentation) · **Статус:** виджет превью фенотипа (VIT-141)

GPUI-обёртка над детерминированными портретами из `vitagene-render`:
кэширует `PreviewAtlas` / PNG-байты / `Arc<gpui::Image>` по ключу
`PreviewKey` и рисует доступный элемент `Role::Image` с `aria_label` /
`aria_description` и необязательной видимой подписью формы (`● Round`,
`≈ Wavy` и т.д.). Состояние мира, RNG, протокол и `apps/desktop` не
затрагиваются; это отдельный `vitagene-ui-*` крейт, которому разрешён
`gpui` по `AGENTS.md` и ADR-0001.

## Публичный API

- `PhenotypePreviewModel` — UI-локальный кэш `PreviewAtlas` + `Arc<Image>`;
  `image_for_visual`, `image_for_optional` (нейтральный default для
  отсутствующего/битого/усечённого `PHN1`), `image_for_raster` (для батча
  лидерборда), `stats`, `cached_images`, `clear`.
- `PhenotypePreview` (`impl Render`) — виджет одного портрета:
  `new`, `from_optional`, `from_layout`, `from_layout_and_optional`,
  `with_model`, `with_element_id`, `with_label`, `set_visual`, `set_theme`,
  `set_size_px`, `set_layout`, `description`, `layout`, `image`.
- `PreviewLayout` из `vitagene-render` задаёт `size_px`, `gap_px`, `theme`,
  `show_label`; готовые варианты — `leaderboard_row` (24 px) и `inspector`
  (64 px).

## Границы и поведение

- Только presentation: рендер растра, ключи кэша, L2-описания и
  детерминизм живут в `vitagene-render`; здесь лишь конвертация PNG в
  `gpui::Image` и сборка элементов.
- Повторный кадр/хит кэша возвращает `Arc<Image>` без перерисовки растра,
  без пере-кодирования PNG и без запросов к хосту.
- Видимая подпись и aria-текст дублируют форму не-цветовым способом;
  паттерны пигментов и контраст мембраны заложены в самом растре.

## Проверки

```sh
cargo test -p vitagene-ui-phenotype
cargo clippy -p vitagene-ui-phenotype --all-targets -- -D warnings
```

Спецификация: [docs/06-interface-gpui.md](../../../docs/06-interface-gpui.md),
[ADR-0021](../../../docs/adr/0021-cell-careers-and-leaderboards.md).
