# shaders

WGSL-шейдеры для `vitagene-gpu` (опционально, этап 8): диффузия/адвекция полей,
инстансные клетки, аддитивное свечение/bloom, GPU-picking. Появятся после
профилирования CPU-эталона и решения о GPU-пути вьюпорта.

Ограничения: GPU не является авторитетным состоянием; детерминизм GPU/float-режимов
маркируется явно. См. [docs/02-architecture.md](../../docs/02-architecture.md) и
[ADR-0004](../../docs/adr/0004-viewport-rendering-strategy.md).
