# Coding Standards (Review Only)

Read during code review. Mechanical rules (strict TypeScript, inline DOM handler exports, Deep Module contract tests, zero Three.js bundle) live in `web/package.json`, `.githooks/pre-commit`, and `.github/workflows/ci.yml`.

## Judgement Criteria

1. **Immutable snapshots before async observation**: Any microtask observer, telemetry collector, or deferred hook must deep-clone mutable inputs (state objects, `Set`/`Map` collections, request bodies) synchronously before scheduling async work so same-frame mutations cannot corrupt observations.
2. **Deep module boundaries (Parnas / Ousterhout)**: Each module in `web/src/console/strangler/` must hide one cohesive design decision behind a strict contract (`*Contract.ts`) with flat guard clauses and no shallow pass-through wrappers.
3. **Explicit contract fields over index signatures**: Avoid relying on untyped `[key: string]: unknown` fields for runtime properties that cross crate or Strangler boundaries; align TypeScript contracts with `docs/api-v1.schema.json` and cover live payload shapes in `web/tests/fixtures/`.
4. **Loading state fidelity**: UI renderers must respect in-flight loading flags (such as `docLoadingKey`) rather than synthesizing placeholder domain content while real disk or API data is pending.
5. **Single source of truth**: Keep operational commands in `package.json` / CLI `--help` and reserve `AGENTS.md` / `CONTEXT.md` for unwritten conventions and non-obvious gotchas.
