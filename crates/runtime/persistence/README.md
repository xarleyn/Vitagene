# vitagene-persistence

**Слой:** L5 · **Статус:** P0/P1 core + компоненты P2–P4
(retention/quota, GC/leases/recovery, health/prune, `.vgs` import, sidecar v2
policy/audit/idempotency/quota-ledger/research metadata, CAS research artifact
store с pin-aware prune, catalog backup/restore, crash-injection тесты,
perf-пример); живая интеграция с Simulation/scheduler — отдельно.

Долговременное хранение миров, checkpoint-ы и ветвление.

## Ответственность

- CAS-хранилище объектов `.vgo` (BLAKE3 digest, Zstd-фрейм на объект, staging, fsync, atomic publish).
- Транзакционный SQLite-каталог (WAL, synchronous FULL): worlds, branches,
  checkpoints, tags, checkpoint_objects, objects, leases; additive sidecar v2
  tables вне `ManifestV1`/`state_hash`/`.vgo`/`.vgs`.
- Манифесты checkpoint-ов, атомарный commit, list/restore/verify, retention и GC.
- Portable `.vgs` export/import (индекс `VGIX`, footer `VGSEND01`), квоты и leases.

## Границы

- Потребляет snapshot DTO из `vitagene-protocol`; не знает про ECS-память, указатели,
  GPU-буферы, Rust-enum дискриминанты и производные кэши.
- Никогда не аппроксимирует восстановленное состояние и не удаляет pins молча.
- Не зависит от GPUI и крейтов симуляции.

Спецификация: [docs/persistence-spec.md](../../../docs/persistence-spec.md),
[docs/protocol/save-format-v1.md](../../../docs/protocol/save-format-v1.md),
[ADR-0005](../../../docs/adr/0005-persistence-cas-and-vgs.md).

## Реализованные API (P0–P4)

### CAS, каталог, репозиторий (P0/P1)

- `CasStore::{put_raw, get_object, get_payload, get_checked, inspect_header, raw_object_bytes}`
  — `.vgo` v1 + Zstd, лимиты `CasLimits` (raw/compressed/window), no-clobber publish.
- `Catalog` — SQLite WAL/synchronous FULL, schema v2 (`CATALOG_SCHEMA_VERSION = 2`;
  v1 → v2 additive migration в одной `IMMEDIATE` транзакции, v0 создаёт v1+v2
  сразу, повторное открытие идемпотентно, будущая версия отклоняется
  `UnsupportedCatalogVersion`), атомарный `commit` с CAS head, теги/пины/ветки/leases.
- `WorldRepository::{open, open_with_limits, open_with_config, open_in_root}`,
  `commit_snapshot`, `load_checkpoint`, `load_checkpoint_detailed`, `load_manifest`,
  `list_checkpoints`, `branch_head`, `list_branches`, `create_branch`, tags/pins,
  `verify(quick | full)`.
- `CommitRequest::{manual, autosave}` + builder-методы (reasons, parent, pinned,
  tags, compression, generation metrics, journal cursor, `created_at` override для
  детерминированных тестов).

### Retention и квоты (P2)

- `RetentionPolicy` (defaults §7): последние 10 autosave на ветку; часовые за 24 ч,
  дневные за 7 дней, недельные за 4 недели (по одному newest на bucket, union);
  до 20 незакреплённых milestone на ветку; `protect_tagged` (default true).
- `WorldRepository::{plan_retention, apply_retention(policy, now_unix, dry_run)}`
  → `RetentionPlan`/`RetentionReport`: решения по каждому committed checkpoint,
  `prune_candidates`, `protected_excess` (pins/heads/fork roots/tags сверх правил),
  `usage`/`usage_after`. Pruned checkpoint-ы помечаются статусом `pruned`
  (лёгкие метаданные/tags сохраняются), объекты становятся кандидатами GC.
- `RepoLimits { soft_quota_bytes, hard_quota_bytes }` (default 10 GiB / 12 GiB),
  `set_repo_limits`, `repo_limits`.
- `storage_usage()` → `StorageUsage`: `logical_bytes`, `unique_raw_bytes`,
  `shared_bytes`, `physical_object_bytes`, `catalog_bytes`, `staging_bytes`,
  `overhead_bytes`, `physical_bytes`, `object_count`, `checkpoint_count`,
  `pruned_checkpoint_count`, `dedup_ratio` (logical/unique raw),
  `storage_ratio`, `pressure` (`Ok` / `SoftExceeded` / `HardExceeded`).
- Жёсткая квота проверяется в `commit_snapshot` и `import_validated_vgs` после
  публикации объектов, до каталожной транзакции; при превышении возвращается
  `PersistenceError::QuotaExceeded`, новые объекты этого вызова откатываются
  (best-effort), предыдущий head остаётся валидным. Защищённые данные (pins и
  т.п.) никогда не удаляются автоматически; превышение отражается в
  `protected_excess` и `StorageUsage::pressure`.

### GC, leases, staging и crash recovery (P2)

- Leases: `LeaseId`, `Lease`, `Catalog`/`WorldRepository::{acquire_lease,
  acquire_lease_until, renew_lease, renew_lease_until, release_lease,
  list_leases, active_leases, expire_leases}`. Любой активный lease
  консервативно трактует все CAS-объекты как помеченные (read/write guard
  репозитория); просроченные leases игнорируются GC и чистятся
  `expire_leases(now)`.
- `GcOptions { now_unix, grace_period_secs (default 24h), staging_max_age_secs
  (default 24h), clean_staging }`;
  `gc_plan`, `gc_dry_run`, `gc_apply`, `gc(options, dry_run)`.
  Mark roots: все committed checkpoints, pinned/tagged checkpoints, heads и
  fork checkpoints веток, плюс транзитивный обход манифестов и
  `checkpoint_objects`. Sweep — только unmarked `.vgo` старше grace (mtime);
  `grace_period_secs <= 0` — немедленно. Dry-run не мутирует. При удалении
  объекта удаляются его unreferenced catalog-строки (`objects`,
  `checkpoint_objects` от pruned checkpoint-ов). Отсутствующие/повреждённые
  объекты из mark-замыкания отражаются в плане (`missing_referenced_objects`,
  `corrupt_referenced_objects`).
- `cleanup_staging(max_age_secs, now_unix, dry_run)` — очистка stale-файлов
  `staging/`.
- `recover()` / `recover_with(&RecoveryOptions)` — проверка целостности
  каталога/head-ов, отчёт `missing_objects`/`corrupt_objects`, очистка stale
  staging (если не dry-run), `BranchRecovery` с `head_healthy`/`proposed_head`
  и `proposed_last_good_checkpoint`. Head-ы не меняются и альтернативный
  checkpoint не загружается молча.
- Консервативная блокировка GC: `<world>/locks/gc.lock` через `create_new`
  (+ in-process `writer_lock`). Второй GC/cleanup получает
  `PersistenceError::RepositoryLocked`. Файл снимается RAII при успехе/ошибке;
  после crash процесса его нужно удалить вручную, убедившись, что GC не идёт.

### Health и удаление checkpoint-ов (P2)

- `WorldRepository::{delete_checkpoint, prune_checkpoint, delete_checkpoints}` —
  отказ (`CheckpointProtected`) для pinned, branch head, fork checkpoint;
  `CheckpointNotFound`/`CheckpointPruned` для отсутствующих/уже удалённых.
  Удаление мягкое (status `pruned`), объекты становятся GC-кандидатами.
- `verify_checkpoint(id)` → `CheckpointHealth`: статус, наличие/валидность
  манифеста, state hash, проверка всех достижимых секций (наличие, kind/schema,
  hash, размеры в каталоге), списки missing/corrupt/issues. `verify(quick/full)`
  сохраняет прежнюю сигнатуру/семантику и пропускает pruned checkpoint-ы.

### Save format v2: unified reader, миграция v1→v2, downgrade refusal и `.vgs` v2

- **Unified reader:** `WorldRepository::load_checkpoint_unified` выбирает
  декодер исключительно по `ManifestV1.snapshot_schema_version` (v1 или v2) и
  возвращает `LoadedCheckpointUnified`/`LoadedSnapshot`; неизвестная/будущая
  версия отклоняется `UnsupportedSnapshotSchemaVersion` без частичной загрузки
  и без «попробовать оба формата».
- **Явная миграция:** `WorldRepository::migrate_v1_to_v2(&MigrationV1ToV2Request)`
  → `MigrationResultV1ToV2` (план `MigrationPlanV1ToV2`). Поддерживает dry-run,
  staging через CAS commit barrier, pin/tag политику только для нового
  checkpoint-а, обязательную новую ветку (исходная ветка/pins/tags/checkpoint-ы
  не меняются), атомарную запись provenance sidecar (`CommitProvenance` в той же
  SQLite-транзакции), canonical roundtrip/`state_hash` проверку и отдельный
  отчёт структурной/поведенческой совместимости. Lossless-only маппинг v1→v2
  (`V1ToV2MigrationPolicy::target_config` для v2-only полей) возвращает
  типизированный `PersistenceError::Migration(MigrationError::LosslessImpossible
  { issues })` при любом непредставимом поле. Повтор идемпотентен
  (`already_present=true`), несовпадение target-ветки/head-а или метаданных —
  `PersistenceError::MigrationConflict`.
- **Downgrade refusal:** `downgrade_v2_to_v1` / `downgrade_checkpoint_to_v1`
  всегда возвращают `PersistenceError::DowngradeNotSupported` без мутаций;
  v1-загрузчик (`load_checkpoint`) и v1 `.vgs` export отвергают v2 checkpoint-ы;
  `read_vgs_v1_bytes`/`read_vgs_v1_file` отвергают major 2.
- **Portable `.vgs` v2:** `export_vgs_v2` / `WorldRepository::export_vgs_v2`
  (major 2, `VGIX` v2 с branch metadata, v1/v2 snapshot roots, journal segments
  как обычные `JournalSegment` секции замыкания); `read_vgs_bytes`/`read_vgs_file`
  читают major 1 и major 2 (major 1 по-прежнему только v1 snapshots), а import
  сохраняет `CheckpointId`, manifest, объекты journal и branch metadata
  (имя/head/fork/created_at) через `ImportBranchInput`. Политика версий:
  неизвестный major → отказ, неизвестный minor принимается только при
  `flags == 0` и понятных схемах/kind-ах, любой ненулевой flag — неизвестная
  обязательная возможность → отказ. v1 `.vgs` байты/фикстуры не изменились.

### Portable `.vgs` export/import (P3)

- `export_vgs` / `WorldRepository::export_vgs` — без изменений контракта.
- `VgsImportOptions { collision_policy, head_policy, compression_level, limits,
  created_at }` + builder-методы; `ImportCollisionPolicy::{FailOnConflict
  (default), SkipIdentical}`, `ImportHeadPolicy::{NeverOverwrite (default),
  FillEmpty, ReplaceHead}`.
- `WorldRepository::{import_vgs, import_vgs_bytes, import_validated_vgs}` и
  free-функция `import_vgs` → `VgsImportSummary`. Валидация контейнера
  выполняется до мутаций; объекты stag-ятся в CAS с проверкой digest;
  каталог (world/branches/checkpoints/objects/closure/heads) регистрируется
  одной SQLite `IMMEDIATE` транзакцией. Исходные manifest/checkpoint ID и
  state hash сохраняются. При ошибке до/во время каталожной транзакции
  каталог не меняется, созданные этим вызовом объекты откатываются
  best-effort (при crash могут остаться orphan-объекты для GC). Существующий
  head ветки не перезаписывается без явного `ImportHeadPolicy::ReplaceHead`.
  Отсутствующий в контейнере/каталоге parent обнуляется в catalog `parent_id`
  (манифест сохраняет исходную ссылку).
- Streaming reader: `read_vgs_file` читает контейнер через `seek` + чтение
  записей по offset (без полной копии файла-контейнера в памяти), но
  `ValidatedVgs` всё ещё материализует payload-ы для проверки замыкания и
  state hash.

### Sidecar schema v2: audit, proposals/approvals, idempotency, policy, research, quota ledger

Sidecar-таблицы живут в `catalog.sqlite` (`PRAGMA user_version = 2`), но
полностью изолированы от v1 (VIT-65 добавляет аддитивные
`sidecar_proposal_payloads` для канонических байтов предложений и
`sidecar_idempotency_actors` для actor-привязки идемпотентности — итого 11
таблиц, `user_version` остаётся 2): `ManifestV1`, `state_hash`, `ObjectKind 1..=14`,
`.vgo`/`.vgs` и checkpoint-полезная нагрузка не меняются, а v1-таблицы каталога
не затрагиваются миграцией. Все записи привязаны к
`SidecarContext { world_id, branch_id, tick, phase, command_seq }`; текстовые
поля ограничены по длине, не содержат control chars и проверяются на
credential-like паттерны (`SidecarSensitiveMaterial`). Столбцов/полей под
prompt-ы, секреты, произвольные model transcripts или payload-ы артефактов нет;
opaque-поля — только канонические protocol/result bytes в пределах лимита.

- **Provenance/audit:** `Catalog::{put_provenance, get_provenance,
  query_provenance}` + `ProvenanceRecordV1` (канонические байты),
  `ProvenanceFilter`, `ProvenanceRecordRow`. Записи immutable, дубликат
  `(proposal_id, approval_id)` отклоняется `SidecarConflict`; контекст сверяется
  с `world_id`/`branch_id`/`applied_at_tick` записи.
- **Proposals:** `Catalog::{store_proposal, get_proposal, list_proposals,
  expire_proposals, revoke_proposal, consume_proposal}`, `InterventionProposalV1`
  валидируется и хранится с preconditions/hash/idempotency key/kind/origin;
  lifecycle `open → consumed | revoked | expired`, expiry по tick-границе
  (`tick >= expires_at_tick`). `consume_proposal` — single-use.
- **Approvals:** `Catalog::{issue_approval, get_approval, expire_approvals,
  revoke_approval, consume_approval}`. `issue_approval(..., trusted_local_ui)`
  требует `trusted_local_ui = true` (host-level policy assertion, не wire-поле),
  проверяет binding `(proposal_id, content_hash)` с open proposal; approval
  всегда single-use и с `expires_at_tick > issued_at_tick`.
  `consume_approval(context, approval_id, proposal_id, content_hash)` одной
  транзакцией проверяет binding/context/expiry/single-use и атомарно consumes
  approval + proposal; ошибка откатывает оба.
- **Durable idempotency:** `Catalog::{record_idempotency, get_idempotency}` +
  `IdempotencyInput`/`IdempotencyOutcome::{Created, Replayed}`/`IdempotencyRecord`.
  Уникальность `(world_id, branch_id, key)`; тот же `content_hash` + binding
  возвращает кэшированный `result_payload` (`Replayed`), другой `content_hash` —
  `IdempotencyConflict { existing_content_hash, incoming_content_hash }`, другой
  context/request_id/command_id/proposal/approval — `SidecarConflict`.
- **Policy/capability grants:** `Catalog::{grant_policy, get_policy_grant,
  query_policy_grants, expire_policy_grants, revoke_policy_grant,
  consume_policy_grant}` + `PolicyGrant`/`PolicyGrantQuery`/`StoredPolicyGrant`.
  Грант связывает actor+capability с полным контекстом, имеет `expires_at_tick`,
  опциональный `max_uses` и состояния `active/revoked/expired`; consumo проверяет
  точное совпадение actor/capability/context, expiry и лимит использований.
- **Research jobs/artifacts metadata:** `Catalog::{put_research_job,
  get_research_job, set_research_job_pinned, put_research_artifact,
  get_research_artifact, list_research_artifacts,
  list_all_research_artifacts, set_research_artifact_pinned,
  prune_expired_research, preview_prune_expired_research,
  revoke_research_job}` + `ResearchJob`/`ResearchArtifact`/
  `ResearchPruneReport`. Хранятся только метаданные и
  `content_hash`/`size_bytes` (без байтов артефактов); expired unpinned metadata
  удаляется prune-ом, pinned записи сохраняются и учитываются в
  `pinned_retained`; внешние файлы не трогаются.
- **Quota accounts + ledger:** `Catalog::{set_quota_limits, get_quota_account,
  reserve_quota, consume_reserved_quota, release_reserved_quota, consume_quota,
  adjust_consumed_quota, list_quota_ledger}` + `QuotaAccount`/
  `QuotaLedgerEntry`/`QuotaOperation`. `consumed + reserved` проверяется против
  опционального `hard_limit` (`SidecarQuotaExceeded`, атомарный откат),
  `soft_limit` только отражается `soft_limit_exceeded()`. Каждая мутация пишет
  ledger-строку в той же `IMMEDIATE` транзакции; `idempotency_key` защищает от
  повторного reserve/списания; ledger хранит контекст и append-only историю.

### CAS research artifact store (VIT-95)

- `ResearchArtifactStore::{open, with_limits}` — content-addressed хранилище
  сырых байтов исследовательских артефактов в
  `<root>/research_artifacts/objects/ab/cd/<blake3>.bin` (staging + fsync +
  no-clobber publish, как у `.vgo` CAS). Адресация — сырой BLAKE3-256 digest;
  `get_artifact`/`verify_object` пересчитывают hash и отклоняют подмену
  (`CorruptObject`), `verify_all(catalog)` проверяет все blob-ы, на которые
  ссылаются sidecar-метаданные.
- `ResearchArtifactLimits { max_artifact_bytes (default 64 MiB), quota_scope
  (default `research_artifacts`), quota_unit (default `bytes`) }` — явный
  per-artifact лимит (`SizeLimitExceeded`) и квота через sidecar v2
  `Catalog::{set_quota_limits, reserve_quota, consume_reserved_quota,
  release_reserved_quota, adjust_consumed_quota}`.
- `put_artifact(&catalog, &ResearchArtifact, bytes)` проверяет размер,
  `content_hash == blake3(bytes)`, `size_bytes == len`, отклоняет
  credential-like/секретные байты (`validate_opaque_payload`), делает
  `reserve_quota` → публикация blob-а (или dedup существующего проверенного
  blob-а) → `put_research_artifact` (sidecar metadata только hash/size/метки,
  без байтов) → `consume_reserved_quota` для нового объекта или
  `release_reserved_quota` при dedup/ошибке. Метаданные привязаны к
  `ResearchJob`/`SidecarContext`, как в sidecar v2.
- `prune_expired(&catalog, at_tick, &context)`: сначала
  `Catalog::prune_expired_research(at_tick)` (удаляются только expired
  unpinned metadata; pinned остаются), затем удаляются только blob-ы, на
  которые не осталось ссылок ни одной выжившей metadata-записи (pinned и общие
  blob-ы сохраняются), а освобождённые уникальные байты возвращаются в квоту
  через `adjust_consumed_quota` (`ResearchArtifactPruneReport`:
  metadata/objects_removed/bytes_freed/objects_retained/quota_refunded).
- `Catalog::list_all_research_artifacts()` — детерминированный список metadata
  по `artifact_id` для prune/verify.

### Leaderboard snapshot archive (VIT-143)

- `LeaderboardArchive::{open, open_existing, from_store}` поверх
  `ResearchArtifactStore` + sidecar v2 research metadata. Снимок
  `vitagene_protocol::leaderboard_archive::LeaderboardSnapshotV1` хранится как
  канонический JSON-артефакт (`label = "leaderboard-snapshot"`, media type
  `application/vnd.vitagene.leaderboard-snapshot.v1+json`) в
  `<world>/research_artifacts/objects/...`; в SQLite лежат только job/artifact
  метаданные, digest/размер, pin/expiry и `SidecarContext`. Это вне
  `ManifestV1`, `state_hash`, `ObjectKind`, `.vgo`/`.vgs`; промптов/секретов и
  свободного текста нет.
- `publish_snapshot(&catalog, &snapshot, &PublishLeaderboardSnapshot)` /
  `import_snapshot_bytes` проверяют канонический JSON и digest до записи,
  создают `ResearchJob` (`leaderboard-archive`/`archived`) при необходимости,
  резервируют/списывают квоту через существующий `put_artifact`, поддерживают
  идемпотентный повтор того же `artifact_id` с тем же содержимым
  (`deduplicated=true`) и отклоняют конфликт содержимого
  `SidecarConflict`. Context world/branch должен совпадать со снимком.
- `load_snapshot` / `load_all_snapshots` / `verify_all` перечитывают blob с
  проверкой BLAKE3 (`CorruptObject` при подмене файла), размера из метаданных,
  каноничности JSON и `LeaderboardSnapshotV1.digest`
  (`PersistenceError::Protocol(ProtocolError::DigestMismatch)` при подмене
  digest/полей; `InvalidPayload` для неканонического JSON). `list_snapshot_artifacts`
  возвращает метаданные в `artifact_id` порядке.
- `ResearchArtifactPruneReport`/`prune_expired` делегируют существующему
  pin-aware prune: pinned expired метаданные и их blob-ы (включая общие)
  переживают prune; removed unpinned unique bytes возвращаются в квоту через
  `adjust_consumed_quota`. `set_snapshot_pinned` (и
  `Catalog::set_research_artifact_pinned`/`set_research_job_pinned`) управляет
  pin-флагом; квота может отклонять новые записи `SidecarQuotaExceeded`, но
  никогда не удаляет pinned данные.

### Catalog backup/restore и recovery hardening

- `Catalog::backup_to(destination)` / `WorldRepository::backup_catalog(destination)`
  → `CatalogBackupInfo`. `rusqlite` в workspace собран без feature `backup`,
  поэтому используется SQLite `VACUUM INTO` во временный staging-файл рядом с
  каталогом; затем проверяются `PRAGMA integrity_check`, `user_version` и
  наличие v1+sidecar таблиц, файл fsync-ится и атомарно переименовывается в
  `destination`. Живой каталог, его `-wal`/`-shm`/`-journal` не изменяются и не
  удаляются; destination не должен существовать и не может совпадать с живым
  каталогом/его companion-файлами (`BackupDestinationExists`/
  `InvalidBackupTarget`). Ошибка удаляет только собственный staging.
- `restore_catalog_backup(backup, target)` восстанавливает проверенный backup
  только в **новый** путь (существующий target отклоняется, живая БД никогда не
  перезаписывается молча), копируя через staging + verify + fsync + atomic
  rename.
- `cleanup_stale_backup_artifacts(catalog_path, now, max_age)` /
  `Catalog::cleanup_stale_backup_artifacts(max_age)` удаляют только файлы с
  детерминированными префиксами `<catalog>.backup-staging-*` /
  `<catalog>.restore-staging-*` и lock `<catalog>.backup.lock` старше `max_age`;
  `Catalog::open` и `backup_to` вызывают очистку с
  `DEFAULT_BACKUP_STALE_AGE_SECS = 3600`. Свежий backup-lock удерживает
  конкурентный backup (`RepositoryLocked`); GC lock `locks/gc.lock` эта очистка
  не трогает.

## Лимиты и значения по умолчанию

- `.vgo`: raw ≤ 64 MiB, compressed ≤ 64 MiB, Zstd window log ≤ 26 (64 MiB);
  автосейв Zstd level 3, ручной/импорт level 6; переопределяется явно.
- `.vgs`: `VgsLimits::default()` — roots ≤ 1024, entries ≤ 1_000_000,
  branches ≤ 1024 (`max_branches`), total decompressed ≤ 8 GiB,
  container ≤ 8 GiB, object limits как у `.vgo`.
- Retention: константы `DEFAULT_*` в `retention.rs` (10 autosaves, 24h/1h, 7d/1d,
  4w/1w, 20 milestones, `protect_tagged=true`).
- Quotas: `DEFAULT_SOFT_QUOTA_BYTES = 10 GiB`, `DEFAULT_HARD_QUOTA_BYTES = 12 GiB`;
  резерв роста каталога при commit/import: `CATALOG_COMMIT_RESERVATION_BASE_BYTES
  = 4096` + `CATALOG_COMMIT_RESERVATION_PER_OBJECT_BYTES = 256` на объект.
- GC grace / stale staging: 24h (`DEFAULT_GC_GRACE_PERIOD_SECS`,
  `DEFAULT_STAGING_MAX_AGE_SECS`).
- Backup stale staging/lock age: 1h (`DEFAULT_BACKUP_STALE_AGE_SECS = 3600`).
- Время в catalog/retention/GC — Unix seconds (`i64`), `CommitRequest::with_created_at_unix`
  и `*Options::now_unix` позволяют детерминированные тесты.

## Тесты и замеры

- `tests/repository.rs`, `tests/golden_fixtures.rs`, `tests/vgs.rs` — P0/P1 и
  базовый `.vgs` (сохранены без изменения контракта).
- `tests/retention_quota.rs` — union/retention, protections/protected_excess,
  dry-run/apply, usage/dedup, hard quota rejection, защита pins.
- `tests/gc_recovery.rs` — mark/sweep, grace, shared objects, lease lifecycle,
  lock-file, staging cleanup, recover missing/corrupt.
- `tests/import_crash.rs` — `.vgs` import roundtrip/collisions/limits/quota,
  delete protections, per-checkpoint health, crash-injection до/после
  публикации/манифеста/каталожной транзакции.
- `tests/migration_v2.rs` — v1→v2 migration success/dry-run/idempotency/conflict,
  lossless-impossible typed error без мутаций, originals/pins/tags/branch
  untouched, downgrade refusal, unified reader v1/v2.
- `tests/vgs_v2.rs` — `.vgs` v2 export/import/read (checkpoint id, manifest,
  journal segments, branch metadata), minor/major/flags policy, v1-reader
  refusal, corruption/limits, неизменность v1 golden fixture.
- `tests/sidecar_v2.rs` — миграция v1→v2 и v0→v2, отклонение будущей версии,
  reopen-persistence, expiry/revocation, idempotency replay/conflict, policy
  grants, quota ledger accounting/limits/replay, research metadata prune,
  backup/restore roundtrip, stale staging/lock cleanup без удаления live DB,
  transaction rollback через simulated SQLite triggers, отсутствие
  prompt/secret-столбцов и отклонение credential-like текста, изоляция
  sidecar от manifest/state_hash/ObjectKind/.vgs.
- Perf smoke (ignored/manual):
  `cargo run -p vitagene-persistence --release --example persistence_perf -- --pages 10000`
  (пример поддерживает 10k/100k страниц; в debug-прогоне 10k страниц/20 013
  объектов на Windows commit занял ~148 с из-за синхронного fsync на каждый
  объект, load ~1.3 с, verify_checkpoint ~1.3 с, GC ~2.2 с; это измерение
  reference-пути, не обещание производительности).

## Оставшиеся пробелы (P2–P4)

- Нет scheduler checkpoint barrier и живой интеграции `Simulation::capture/restore`
  (крейт работает с snapshot DTO/фикстурами; интеграция — отдельная задача).
- Нет асинхронной очереди capture, backpressure, прогресса сохранения и
  ограниченной памяти при capture; commit синхронный и делает fsync на каждый
  новый объект (главный вклад в latency больших checkpoint-ов).
- Milestone-детекторы/пороговые триггеры и replay-исполнение не входят
  в этот крейт (см. `vitagene-replay`/протокол); replay/parquet-экспорт
  аналитики не реализованы здесь. Миграция v1→v2 намеренно lossless-only:
  непредставимые v1-поля (scenario_id, accumulators/events, resources/phenotype,
  transport_state/pending_signals, detectors, analytics, не-PCG RNG state и т.п.)
  дают типизированный `MigrationError::LosslessImpossible`; CLI-команда миграции
  живёт в `vitagene-headless migrate`.
- XOR-дельты (опциональная фаза 2) не реализованы — только полные `.vgo`.
- Полностью потоковый импорт без материализации payload-ов в памяти не сделан.
- `recover()` сообщает и предлагает последний здоровый checkpoint, но не
  перестраивает каталог; для офлайн-пересборки из CAS-манифестов есть
  `fsck_repository` / `WorldRepository::fsck` (`FsckOptions { dry_run, repair,
  repair_heads }`, `FsckReport`): catalog/objects/checkpoint_objects/branches
  пересобираются атомарно и идемпотентно, head меняется только с
  `repair_heads`, CAS-порча не стирается, а corrupt catalog quarantine-ится
  перед пересборкой. Теги/pins/sidecar-таблицы не восстанавливаются из CAS
  манифестов (они сохраняются, если каталог читаем).
  Backup каталога использует `VACUUM INTO` (SQLite backup API feature не
  включён в workspace `rusqlite`), не поддерживает инкрементальный/расписательный
  backup и требует, чтобы staging и destination были на одной ФС (атомарный
  rename); restore намеренно не перезаписывает существующий/live каталог —
  оператор сам подменяет файл после проверки. Секреты/prompt-ы не хранятся
  структурно; проверка credential-like паттернов эвристическая (не заменяет
  внешний secret scanning).
- GC полагается на mtime для grace; каталог не хранит `added_at`. Lock-файл GC
  после crash процесса требует ручного снятия (в отличие от stale backup-lock,
  который чистится по возрасту); multi-process координация писателей ограничена
  CAS + SQLite + GC lock, читатели должны брать lease.
- Квота считает фактический `physical_bytes` (объекты + catalog/WAL/SHM +
  staging) после записи объектов, с консервативным резервом на рост каталога;
  точная оценка будущего размера SQLite-страниц не делается.
- Unreferenced entry-объекты в `.vgs` (если контейнер содержит лишние записи)
  stag-ятся в CAS, но не попадают в `objects` каталога и убираются GC как
  orphan-объекты после grace.
