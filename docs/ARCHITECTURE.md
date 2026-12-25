# DBE<sub>2</sub> Architecture

How DBE<sub>2</sub> is structured, how data flows through it, and where the
important algorithms live.

## Overview

DBE<sub>2</sub> is a [Tauri 2](https://tauri.app) desktop app with a **Rust engine** and a **React UI**.
Every parser and algorithm lives in one Rust crate, `crates/dbe2-core`. The desktop app links
it natively and runs analyses on a background thread; the same crate is compiled to WebAssembly
(`crates/dbe2-wasm`) for browser development, Web Workers, the CLI and the test suite. One
engine therefore serves every runtime, and results are the same everywhere.

```
┌──────────────────────────── WebView (UI only) ─────────────────────────────┐
│  App.tsx (Workspace) & MobileWorkspace                                     │
│  ├── OperationPalette   add pipeline nodes (click or drag)                 │
│  ├── FlowCanvas         React Flow canvas rendering the pipeline           │
│  └── OutputPage         ERD, SQL, FDs, keys, normal forms, report          │
│                                                                            │
│  Hooks:     useWorkflowGraph (thin React Flow state adapter -> Rust)       │
│             useNormalization (run lifecycle) → engineClient                │
│             useResultViews (asks the engine for a result's views by id)    │
│  src/engine: WebAssembly loader + JSON bridge (`engine('workflow.*', …)`)  │
│  src/services: thin TS wrappers over Rust, Tauri v2 plugins (os, store,    │
│                clipboard-manager, log, dialog, fs), ONNX Web Workers       │
└───────────────┬───────────────────────────────────────┬────────────────────┘
                │ Tauri commands (desktop)               │ WebAssembly (browser,
                │ engine_upload_path / engine_upload /   │ worker, tests, CLI)
                │ prepare / finish / cancel / call       │
┌───────────────▼───────────────────────────────────────▼────────────────────┐
│ Rust engine — crates/dbe2-core                                           │
│   workflow (petgraph)                       operations catalog, topology,  │
│                                             edge/sequence rules, planner,  │
│                                             pure canvas graph state machine│
│   nl (strsim)                               NL anchors, Unicode/OSA hygiene│
│                                             lexical & hybrid cosine scorer │
│   file_list · result_views                  file rules, unified UI views   │
│   csv · encoding · spreadsheet (calamine)   ingest                         │
│   data_utils · data_processor               cleaning, atomicity, profiling │
│   relations                                 column classifier, cross-file FKs│
│   fd_miner                                  partition-refinement FD mining │
│   keys                                      primary keys, 1NF child tables,│
│                                             re-join check on the data      │
│   normalization                             closures, keys, cover, 2NF/3NF/│
│                                             BCNF, chase, preservation      │
│   naming                                    relation ids, prompts & names  │
│   schema · ddl · legacy · reports · erd_dot outputs                        │
│   analysis · pipeline                       per-table analysis, whole runs │
│   api                                       JSON dispatcher for every call │
│   js                                        JavaScript-compatible number,  │
│                                             date and collation semantics   │
└────────────────────────────────────────────────────────────────────────────┘
```

### Runs in two phases

The chosen language model names tables between the engine's two phases:

1. `prepare` always validates the requested pipeline (no caller can skip it; the engine is the authority), reads every file (spreadsheets become one table per sheet), runs the selected
   operations for each table and returns the naming questions (column lists only).
2. The UI asks the language model for names (`engine_name_relations`), then `finish` applies user and model names, detects
   cross-file foreign keys, assembles the schema and builds every output.

In the desktop app, files opened via OS file associations, native drag-drop (`dragDropEnabled: true`), or the native file dialog (`pick_data_files`) are authorized by path and read directly in Rust (`engine_upload_path`) with zero IPC byte copy; browser/legacy files fall back to `engine_upload`. Progress streams back over a Tauri channel and `engine_cancel` sets a flag the engine checks between steps and inside FD mining. Desktop platform detection, clipboard writes, disk-backed settings (`settings.json`), and structured logs use official Tauri v2 plugins (`os`, `clipboard-manager`, `store`, `log`). In the browser the WebAssembly build runs in a Web Worker and cancelling terminates the worker.

### The cleaning agent

Cleaning is done by a language model that works on each table through tools. The desktop UI calls `engine_review` before
`engine_prepare`:

1. `pipeline::benches` makes a workbench (`agent::Bench`) for each table: the repairs the cleaning rules suggest
   (`cleaning::clean`), and the dependencies whose meaning is unclear.
2. `src-tauri/src/agent.rs` lets the decision model, if one is downloaded, rate the open questions
   (`/v1/systemone`). Only models that llama.cpp lists with the output `decisions` can do this; others with "decision" in
   their name are refused with a message. What it is sure about is settled.
3. The language model then calls tools: `look_at_column`, `look_at_rows`, `show_suggestion`, `decide_suggestions`,
   `replace_value`, `check_rule`, `decide_rules`, `finish`. The bench runs each call and checks it: columns and values
   must exist, digits must stay the same, and a replacement must not contradict the rest of the table. A refused call
   goes back to the model with the reason. The loop ends at `finish`, after 40 turns, or when the model is stuck. A local
   model also has a time limit, and must decide after six looks in a row. If it stops early, the suggestions the decision
   model supports are made and the rest is left alone.
4. The decisions go to `engine_prepare` as `reviewDecisions`. What was not approved is not changed. Dependencies judged
   coincidental are left out of keys and schema (`review::drop_coincidences`), without making a split lossy.

The three parts vote. A local language model cannot reject a repair that the algorithms suggest and the decision model
supports (`Bench::disagrees`), and it is not asked about column rules (`Bench::leave_open_rules`): Qwen3.5 2B gave
opposite answers on CUDA and Vulkan, and Qwen3.5 4B called four correct rules of one table coincidences. The decision
model settles a rule only when it is at least 90% sure; otherwise the algorithms decide. Claude judges rules too, and its
word is final. Once everything is decided, a local model gets three more turns to look for errors the
rules missed.

`keptOriginals` lists the repairs the user undid. With `cleaningNeedsModel`, which the interface always sets, a table
without decisions is not cleaned. Without that option (command line, tests) every suggestion of the rules is applied.

### Models

`src-tauri/src/models` is the gateway to Hugging Face. Nothing is bundled or downloaded without a click.

- `hub.rs`: search, file lists, and downloads that continue after a break. Only GGUF files (data, no code), at a pinned
  commit, checked against the SHA-256 that Hugging Face lists.
- `runtime.rs`: a pinned llama.cpp server, checked the same way and run as a separate process on 127.0.0.1 with a random
  port and key. It frees its memory after five idle minutes and ends with the app.
- `gpu.rs`: finds dedicated graphics cards through the installed NVIDIA driver and Vulkan, both loaded while running.
- `token.rs`: the optional Hugging Face token, in the system's credential store.

The graphics card runs the models only. The dependency search was tried on it too (CUDA, one hash insertion per row): on a
GTX 1050 Ti one test over 100,000 rows took 0.53 ms, against 0.13 ms on one processor core, which can stop as soon as a
rule is clearly broken. The search uses all processor cores instead.

`plausibility::keep_meaningful` runs after key discovery. For tables with 100 rows or more, or 10 columns or more, it keeps
only the dependencies a designer would act on: evidence is counted per entity, quantities identify nothing, and a column that merely names an
identified entity gets no table of its own. A model's verdict settles the doubtful ones. `stacked::split` separates
tables under each other before a file is read. All of this is off when *Clean data with the language model* is off.
`cargo run --release -p dbe2-core --example erd_eval` compares the result with hand-made designs (`examples/erd-eval`).

The result's `dataCleaning` holds the repairs, open issues, ignored dependencies and how the review went.

### Naming modes

`namingMode` decides how new relations are named. `model` (default) asks the on-device model between the two phases;
`rules` skips the model and names each relation from its key columns (`naming::rule_name`: identifier words such as
`id`, `code` and `no` are dropped, the rest title-cased and joined, so `order_id, line_no` becomes "Order Line"). The
toolbar switch (*AI names / Key names*) sets it for every workspace (`useModelNaming`). Names the user typed always win.

### Parallelism and memory

- **Across files** (native only): `pipeline::analyze_files_parallel` gives each file its own scoped thread, largest
  file first, and starts a file only when its estimated peak memory (about 20 × its size) fits the budget
  (`memoryBudgetMb`, default half of the available memory). Workers send progress over a channel; the calling thread
  merges it into one percentage and passes a cancel request on through a shared flag. Relation ids come in a block per
  file (`RELATION_ID_BLOCK`), in sequential runs too, so the result does not depend on the number of threads.
- **Inside a file**: per-column and per-relation work uses the rayon pool (`par_map`). The desktop app reserves one core
  for its window (`reserve_cores(1)`).
- **Cells** (`table::Cell`) are 24 bytes. Text up to 22 bytes is stored inline; longer text is an `Arc<str>` shared by
  every relation that holds the value, so projections copy no text.
- **Compact results**: above 999,999 cells (`COMPACT_RESULT_CELLS`) relations report `rowCount` instead of their rows,
  each relation's data is exported once as CSV, and a multi-file run releases the rows of intermediate normal forms as
  soon as a table is analysed (`Relation::release_rows`, `Relation::shadow`).

### Compatibility layer

The engine replaced a TypeScript implementation. `js.rs` reproduces the JavaScript behaviour
the outputs depended on (`Number()` coercion, `toFixed`, `toLocaleString`, `localeCompare`,
`Date.parse`), and the TypeScript modules in `src/services` keep their original APIs as thin
wrappers, so the existing test suite (golden files included) runs unchanged against Rust.

Spreadsheets are read by `calamine` in Rust. SheetJS remains only as a fallback for formats
calamine does not decode (`.xlsb` short-cell records, BIFF2-5 `.xls`, SpreadsheetML 2003 `.xml`
and flat `.fods`).

## The processing pipeline

The canvas selects which operations run. `analysis::analyze_rows` (Rust)
executes them for one table; `pipeline::prepare` / `finish` call it for one
file or for every file.

1. **Ingest** — `spreadsheetProcessor` first turns each visible sheet of an Excel or OpenDocument workbook into an in-memory CSV (so a workbook is a multi-file run with one table per sheet); then `CSVProcessor` parses each file (delimiter sniffing, quoted
   fields, duplicate header repair; large files stream).
2. **Clean / profile** — empty and null-like cells are normalized; column
   types and multi-valued columns are reported. A column counts as
   multi-valued only if a large share of its cells are lists of short items
   and it is not free text.
3. **Classify** — each column gets an entity tag (e-mail, price, id, …) from
   column-name and value evidence.
4. **Mine FDs** — lattice search with partition refinement. Missing values are
   one value (`nullSemantics: 'equal'`, default) or all distinct. Exact and
   approximate dependencies are returned; **only exact ones** feed keys and
   normal forms unless `acceptApproximateFDs` is set. A time budget and an
   abort signal stop long searches and flag the result as truncated.
5. **Keys** — all candidate keys by the Lucchesi–Osborn algorithm (each key is reached from another by
   swapping in the left side of a dependency, so the work is polynomial per key); `chooseKey` picks one that
   is unique and has no missing cells, preferring identifier-like single
   columns, and adds a `row_id` surrogate when none exists.
6. **Normalize** — 1NF (non-destructive), 2NF, Bernstein 3NF synthesis, BCNF, 4NF (multivalued dependencies mined on the data, Fagin decomposition, chase with MVDs; `crates/dbe2-core/src/mvd.rs`)
   decomposition.
7. **Verify** — chase (lossless with respect to the FDs), re-join of the
   projections on the data (lossless on this data), and dependency
   preservation by projected closure. The report shows both lossless verdicts.
8. **Relate (multi-file)** — foreign keys are inclusion dependencies scored by
   containment, coverage, name similarity and type; accidental containment
   between dense id sequences is rejected; nullable foreign keys are marked
   optional.
9. **Assemble** — `buildSchema` gives every normalized relation a unique name,
   keeps the key chosen for each file on the relation that holds it, and
   attaches each cross-file foreign key to the relations that actually contain
   the columns.
10. **Emit** — Mermaid ER diagram, DDL (PostgreSQL, MySQL, SQLite or ANSI) with
    inferred sized types, `NOT NULL` and `UNIQUE`, tables ordered parents
    first, and a Markdown report. Text from the input files is escaped.

## Why the FD miner is fast enough

A column that is nearly unique on the full data (`nearKeyRatio`, default 0.9) is not used as a determinant, and neither
are its supersets: on wide tables two unrelated measures together are a key by accident, with a dependency to every
other column. When mining runs on a sample, a key found in the sample is confirmed on the full data before it yields
dependencies, so a composite key whose part merely looks unique in the sample (an order id with three lines per order)
is still found. The time budget covers all sampling rounds together.


Columns are integer-encoded once. Partitions are refined along the LHS
lattice, reusing the parent's partition, and only the previous level is kept
in memory. `X → Y` holds exactly when refining π(X) with Y creates no new
classes; violation counts fall out of the same step, giving approximate FDs.
Supersets of keys and non-minimal determinants are pruned. Limits: LHS size is
capped (default 4) and the search stops at the time budget; both are reported.

## Natural-language workflow builder

```
NLCommandBar → useNLWorkflow → resolver (keywords, then embeddings) → planner → useWorkflowGraph
                                   └ EmbeddingProvider: bundled MiniLM, native Candle on desktop + Android (`nl_embed`)
                                     | Web Worker (ONNX/WASM) in browsers or as desktop fallback | none
```

- `crates/dbe2-core/src/nl/` owns all deterministic NL logic (`anchors.rs`, Unicode/OSA `input_prep.rs` using `strsim::osa_distance`, `lexical.rs`, and cosine/threshold `resolver.rs`); `src/services/nlp/workflow/` keeps thin bindings plus IndexedDB anchor caching (`anchorIndex.ts`) and the ONNX Web Worker (`embed.worker.ts`).
- `crates/dbe2-core/src/workflow/operations.rs` is the single source of truth for operations, phases, dependencies, legacy aliases, and mobile goals; `src/config/operations.ts` delegates directly to it, and `ts-rs` generates `src/types/generated.ts` from the Rust structs. Tests fail if an operation has no anchors.
- The plan is previewed as chips (dimmed = added as a dependency). Apply replaces or extends the canvas; the toast Undo restores the previous snapshot in one step.
- The model (`public/models`, 23 MB, sha256-checked) and the ONNX WebAssembly runtime (`public/ort`, copied from `onnxruntime-web` by `scripts/prepare-nl-assets.mjs` before `dev`/`build`) ship inside the installer. `embed.worker.ts` loads them with remote loading disabled. The CSP gains only `'wasm-unsafe-eval'` (WebAssembly compilation, not JavaScript `eval`).
- The interface reaches the engine only through `services/api/backend.ts` (`call(method, ...args)`): Tauri's `engine_call` in the desktop and Android apps, where the WebAssembly engine is never loaded, and the WebAssembly engine as a stand-in backend in the browser build, tests and CLI. The operation catalog is loaded from the backend before the first render.
- Each workspace's workflow graph is owned by the engine (`dbe2_core::workflow::store`): the canvas sends actions (`workflow.dispatch`: add, add with prerequisites, apply a plan, connect, remove, move, undo, redo, load, toggle a phone step) and draws the view the engine returns (nodes, edges, run order, validation, undo/redo). While an edge is dragged the canvas only looks up the targets the engine listed when the drag started (`workflow.connectableTargets`).
- Finished results are owned by the engine (`dbe2_core::results`, LRU of 16, kept as JSON text): each result carries a `resultId`, and the Output page and phone results screen ask for its display views (`result.views` through `engine_call`, or the WASM engine in the browser build) instead of deriving them in the WebView. A result the engine no longer has (after a restart) is handed back once (`result.register`).
- Desktop and Android run the same model natively: `src-tauri/src/embed_model.rs` loads the fp32 `model.safetensors` (91 MB, pinned revision, sha256-checked, fetched by `scripts/prepare-nl-assets.mjs` into `src-tauri/resources/models/all-minilm-l6-v2`, ignored by git) with Candle's BERT, mean-pools and L2-normalises on multi-threaded CPU. Config and tokenizer are copied from `public/models`, so both runtimes tokenize identically. On Android the files are APK assets: `tauri-plugin-fs` copies each to the app cache and returns a real file, which is memory-mapped; `src-tauri/tauri.android.conf.json` restricts Android resources to this model. `createAppProvider` falls back to the worker for the session if `nl_embed` fails; the anchor cache key records which weights answered (`|f32` or `|q8`). On the bench the two agree (cosine mean 0.99, min 0.96) with identical accuracy at `DEFAULT_THRESHOLDS`.
- Pitfall worth knowing: transformers.js only looks for local tokenizer files when `localModelPath` is a path rather than an http(s) URL, so the worker passes `/models/`.

## Workspace tabs

`AppShell` (`src/App.tsx`) hosts one `Workspace` per tab, each inside its own `ReactFlowProvider`. Inactive tabs, and all tabs while the Output page is open, stay mounted but hidden, so graphs, files, results and running jobs survive. State is per tab: the graph hook, uploaded files, result cache (`resultCache.ts`, keyed by tab id) and the engine worker for each run. The embedding worker is shared by all tabs (one copy of the model in memory). Anything DOM-global must be namespaced per tab: React Flow gets `id={tabId}` (marker ids), the edge gradient id and the NL input id include the tab id, and keyboard shortcuts only act in the active tab. Tab state is in `useWorkspaceTabs`; it is not persisted across launches.

## Workflow graphs

Canvas state transitions, canonical chain sorting, `petgraph`-backed topological sorting, edge/sequence rules, history-aware undo/redo, and v1/v2/v3 snapshot validation live in `crates/dbe2-core/src/workflow/`. `useWorkflowGraph` is a thin React state/ref adapter over those pure Rust transitions.

- State updaters stay pure and synchronous via refs mirrored to React state (safe under React StrictMode).
- Snapshots are versioned JSON (`format: "dbe2-workflow"`, `version: 3`); legacy v1/v2 formats still load.
- Operations are registered in `crates/dbe2-core/src/workflow/operations.rs`, the single source of truth for phases, dependencies, and ordering.

## Security notes

- Untrusted text (headers, cell values) reaches Markdown and the ER diagrams. Raw HTML
  in Markdown is not rendered, table/span text is escaped, every name in the Graphviz
  DOT is escaped (`erd_dot.rs`) and the SVG is sanitised with DOMPurify, and the webview
  has a strict Content-Security-Policy (`src-tauri/tauri.conf.json`).
- The webview makes no network requests, and the natural-language box uses a bundled model. The desktop backend makes these: the update check, model searches and downloads the user starts, and requests to the chosen language model (on this computer by default).

## Testing

| Layer | Tool | Location |
|---|---|---|
| Algorithms (FD mining, keys, normal forms, chase, FK detection, SQL types) | Vitest | `src/**/*.test.ts`, `src/tests/` |
| End-to-end pipelines (single and multi-file) | Vitest | `src/tests/pipelineSoundness.test.ts`, `e2ePlatformIntegration.test.ts` |
| Types | `tsc` strict | CI |
| Rust engine and shell | `cargo test --workspace`, `clippy`, `fmt` | `crates/*/src`, `src-tauri/src` |

CI (`.github/workflows/ci.yml`) builds the WebAssembly engine, then runs typecheck → lint →
tests → build for the frontend, and fmt → clippy → test for the Rust workspace on Linux,
Windows and macOS. The Vitest suite exercises the Rust engine through its WebAssembly build.

## Release engineering

Tag-driven: pushing `vX.Y.Z` triggers `.github/workflows/release.yml`. It checks that the tag matches the
version everywhere and creates a draft release. It runs the full CI, then builds the desktop installers
(MSI and EXE, DMG for two architectures, deb, rpm and AppImage, via `tauri-action`) and the signed Android APK
in parallel. It publishes the release only when every file is attached, with a `SHA256SUMS.txt`. See
`docs/RELEASING.md`.
