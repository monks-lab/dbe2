<div align="center">

<img src="public/icon.png" alt="DBE2 logo" width="120" />

# DBE<sub>2</sub>

**Turn raw CSV and spreadsheet files into a verified, normalized relational database: ER diagram, SQL schema, normalized data and a report.**

[![License: MIT](https://img.shields.io/badge/License-MIT-115e59.svg)](LICENSE)
[![Release](https://img.shields.io/github/v/release/monks-lab/dbe2?logo=github&color=0284c7)](https://github.com/monks-lab/dbe2/releases)
[![CI](https://github.com/monks-lab/dbe2/actions/workflows/ci.yml/badge.svg)](https://github.com/monks-lab/dbe2/actions/workflows/ci.yml)
[![PRs Welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](CONTRIBUTING.md)
[![Built with Tauri](https://img.shields.io/badge/Built%20with-Tauri-FFC131?logo=tauri&logoColor=black)](https://tauri.app)
[![Engine: Rust](https://img.shields.io/badge/Engine-Rust-b7410e?logo=rust&logoColor=white)](crates/dbe2-core)

*One app from raw tables to 1NF, 2NF, 3NF, BCNF or 4NF, an ER diagram and SQL. Handles messy data, and works on your machine by default.*

</div>

---

## What is DBE<sub>2</sub>?

DBE<sub>2</sub> is a **free, open-source desktop app** for Windows, macOS and Linux that designs a relational database from the data you already have. It serves two purposes:

- **Database engineering.** Turn flat exports into a normalized, populated database, with the schema checked against your data.
- **Database education.** See every stage of database design, from the first functional dependency to the final SQL, change one step and compare the results.

Drop in one or many files: CSV, Excel workbooks and templates (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.xltx`, `.xltm`, `.xlam`, `.xlt`, `.xla`, `.xlw`), OpenDocument spreadsheets (`.ods`, `.ots`, `.fods`) and Excel 2003 SpreadsheetML (`.xml`). Each visible, non-empty sheet becomes a table. Files are checked first (see [Input checks](#input-checks)). DBE<sub>2</sub> then:

- **cleans and profiles** the data (missing values, atomicity, types, column meaning);
- **mines the functional dependencies** that hold on every row (partition refinement, sampled and validated on the full data);
- **finds every candidate key** (attribute closure and Lucchesi–Osborn enumeration) and picks an identifier-like primary key;
- **finds foreign keys across files** (inclusion dependencies scored by containment, coverage, name and type);
- **normalizes** to 1NF, 2NF, 3NF (Bernstein synthesis), BCNF or 4NF (multivalued dependencies mined on your data);
- **verifies every split**: a chase (with functional and multivalued dependencies) proves the join lossless, a re-join of your rows confirms it, and a projected-closure test reports which dependencies are preserved;
- **generates** an ER diagram, SQL DDL, the normalized data and a report.

## Highlights

| | |
|---|---|
| **Built for messy data** | Typos, spelling variants, mixed number and date formats, placeholders, gaps and repeated rows are repaired before the schema is designed, so one bad cell no longer hides a rule. A language model decides on each repair, the engine checks it, and you can undo it. See [Messy data](#messy-data). |
| **Private by default** | The analysis runs on your machine, and so do the AI models you download. Only if you choose Claude, or enter the address of a remote model server, are samples of your tables sent there. |
| **Verified results** | Only dependencies that hold on every row of the cleaned data, with enough evidence that they are no coincidence, shape the schema, and every decomposition is checked on your data before the report shows it. |
| **Scales to wide, multi-file data** | Files are analysed in parallel within a memory budget. Nine related tables with 431,991 rows and 891 columns (335 MB) take about a minute on a four-core laptop; a table of 999,999 rows or 999 columns takes under half a minute. See [Scalability](#scalability). |
| **Visible, editable pipelines** | Type a goal in plain words or click operations on a React Flow canvas; preview the plan, change it and undo it. |
| **AI models you choose** | Download a language model and a decision model from Hugging Face in Settings. They run on your processor or your graphics card. See [AI models](#ai-models). |
| **One Rust engine** | Parsing, mining, normalization and every output come from one Rust crate: native in the desktop app, WebAssembly in the browser and the command line. |
| **Portable outputs** | Mermaid and Graphviz diagrams, `.sql`, `.csv`, `.md`, `.pdf` and workflow `.json` files. |

## Installation

### Download (recommended)

Use the [**download page**](https://monks-lab.github.io/dbe2/), which picks the installer for your system, or grab one from the [**Releases page**](https://github.com/monks-lab/dbe2/releases):

| Platform | Artifact |
|---|---|
| Windows | `.msi` / `.exe` |
| macOS | `.dmg` / `.app` |
| Linux | `.deb` / `.rpm` / `.pkg.tar.zst` / `.AppImage` |
| Android 7 or newer (64-bit ARM) | `.apk` |

> [!NOTE]
> macOS builds are unsigned. On first launch right-click → **Open**, or allow the app under *System Settings → Privacy & Security*. The Windows installer is not code-signed either, so SmartScreen may ask you to choose *More info → Run anyway*.

> [!NOTE]
> **Android.** The app is not in the Play Store. Open the `.apk` on the phone and allow your browser or file manager to install apps when Android asks. It runs the same engine as the desktop app, entirely on the phone, with an interface made for touch on phones and tablets and the same features: workspaces, *Data*, *Pipeline* and *Results* screens behind a bottom bar, goals, the request box with its plan preview, and a step checklist with undo, redo, open and save instead of the canvas. Files are chosen with the system file picker, and downloads open a *Save as* screen. Large inputs need a phone with plenty of memory. AI table names are off by default on a phone (Settings turns them on).

### Build from source

Prerequisites: **[Bun](https://bun.sh)**, **Rust ≥ 1.94.1** with the WebAssembly target, **wasm-bindgen-cli** (same version as the `wasm-bindgen` crate), and the [Tauri v2 system dependencies](https://tauri.app/start/prerequisites/).

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130
```

```bash
git clone https://github.com/monks-lab/dbe2.git
cd dbe2
bun install
bun run tauri dev    # development (builds the engine first)
bun run tauri build  # production bundle
```

<details>
<summary><b>Linux system packages (Debian/Ubuntu)</b></summary>

```bash
sudo apt update && sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf
```
</details>

## Quick start

1. Launch DBE<sub>2</sub> and give your first workspace a name.
2. Load one or more files with **Upload**.
3. Build a pipeline: type a goal such as *"normalize to 3NF, check lossless join, draw an ER diagram and generate SQL for PostgreSQL"* and press **Build**, or click operations in the sidebar (a locked step adds the steps it needs first).
4. Press **Run**, or **Output** to run and open the results in one go.
5. Browse the results: normal forms, dependencies, keys, cardinalities, the lossless-join and preservation checks, the ER diagram, the SQL schema, the generated files and the full report. Rename any new table, then download what you need.

## The pipeline

A pipeline is a chain of these 20 operations. Each one lists the steps it needs, and the planner, the canvas and the command line share this one definition ([`src/config/operations.ts`](src/config/operations.ts)).

| Phase | Operations |
|---|---|
| Prepare | **Data Loader** (CSV, Excel and ODS files), Data Cleaner, Atomicity Checker, Data Type Profiler, Column Classifier |
| Analyze | FD Miner, Key Discovery, Relation Detector (cross-file foreign keys), Cardinality Analyzer |
| Normalize | 1NF, 2NF, 3NF, BCNF, 4NF, Lossless Check, Dependency Preservation |
| Output | ERD Generator, Relation Generator, SQL Generator, Report Generator |

Pipelines save to and load from versioned JSON (**Save** / **Open**). Older operation names, such as *CSV Data Loader* and *NER Classifier*, are still understood.

## Fourth normal form

BCNF only looks at functional dependencies. A table can be in BCNF and still repeat facts when it holds two independent lists about the same thing. A course's teachers and its books are an example: every teacher is stored once for every book. That is a **multivalued dependency**, `course ->> teacher`. The 4NF step finds these on your data, then splits the table into `(course, teacher)` and `(course, book)`.

- **Exact test.** For every `course`, the rows must be every combination of its teachers and its books.
- **Evidence required.** At least one course must have several teachers and several books, so the dependency is not an accident of the data. A functional dependency is left to BCNF.
- **Proven lossless.** The chase uses the multivalued dependencies too, so each split is proven lossless. Re-joining your rows then confirms it.
- **Limits.** Relations of up to 16 columns are searched, with up to two columns on each side of a dependency. The search has a 15-second time limit per table.

The *Normal Forms* view has a 4NF tab that lists each dependency with its evidence. The report and the files `relations_4nf.json` and `multivalued_dependencies.json` show it too.

## Outputs

- **ER diagram** in the standard academic form of each notation: Chen (Elmasri & Navathe), Crow's foot (Information Engineering), Barker (Oracle CASE) or UML (Connolly & Begg). Drawn with the bundled Graphviz; copy or download as DOT or SVG. A Mermaid ER file is also generated with the outputs.
- **SQL DDL** for PostgreSQL, MySQL, SQLite or standard SQL, with sized types, `NOT NULL`, `UNIQUE`, primary and foreign keys, tables ordered parents first.
- **Normalized data**: one CSV file per table, an INSERT script, and queries that check every foreign key after loading.
- **Report**: what each step found and every check's verdict, shown in the app and exported as Markdown or PDF.

For large inputs (more than about a million cells) the result stays compact: tables report row counts, and each table's data is exported once as CSV (the INSERT script is left out; the CSV files load faster).

## Input checks

Before any analysis, DBE<sub>2</sub> checks what each file really contains, whatever its extension:

- **Not a table.** A PDF, an image, an archive, a program, a Word document, JSON, HTML or program source code is left out, with the reason. The other files are still analysed. A run fails only when no file is left, and then it says why.
- **Disguised workbooks.** An Excel or OpenDocument workbook saved with a `.csv` name is read as a workbook. Delimited text saved with a spreadsheet name is read as CSV.
- **Compression bombs.** A workbook is a ZIP file. DBE<sub>2</sub> measures how far it expands before reading it, and refuses a file that expands implausibly far or needs more memory than the computer can spare.
- **Identical files.** A file with the same contents as another file is analysed once.
- **Files with the same name.** They become separate tables (`data`, `data_2`), and messages call them "data.csv (file 1)" and "data.csv (file 2)".
- **Overlapping files.** Files with the same columns and mostly the same rows are reported, with the number of shared rows and of records that conflict. **Merge overlapping files and run again** on the Output page combines them into one table. Repeated rows are kept once, and for conflicting records the first file's version is kept.

The Output page lists everything the checks found under *Input checks*.

## Messy data

Normalization follows rules such as "a customer has one city". In real files a single typo breaks such a rule on one
row, and the entity behind it disappears from the ER diagram. In the desktop app three parts work together:

1. **Algorithms** find what looks wrong: stray spaces, placeholders such as `N/A`, mixed number and date formats, spelling
   variants, typos, gaps and values that contradict a rule nearly every other row follows. They also find the column rules
   themselves. Several tables under each other in one file are read one by one.
2. **A decision model** (optional) rates every open question: is this repair right, is this column rule real or a
   coincidence of a small sample? A repair that it and the algorithms support is made even if a downloaded language model
   rejects it.
3. **A language model** does the cleaning. It looks at columns and rows with tools, approves or rejects each suggested
   repair, and proposes its own. The engine checks every step: a value must exist, digits must stay the same, and a
   repair must not contradict the rest of the table.

What to expect, measured on six messy public files with the decision model on a GTX 1050 Ti (4 GB):

| Language model | Time per file | ER diagram compared with the algorithms alone |
| --- | --- | --- |
| Qwen3.5 2B | 15 to 57 seconds | The same on all six |
| Qwen3.5 4B | 1 to 6 minutes | Better on one (`hospital`, from 0.76 to 0.96), the same on five |

The 4B repaired two garbled values that no rule could settle, which was enough to reveal the right tables. Column rules are
judged by the algorithms and the decision model, because models of this size get them wrong; Claude judges them itself.
See [examples/erd-eval](examples/erd-eval/README.md).

You see every repair in *Data cleaning* on the result page, with its reason. Tick the wrong ones to restore the original
values and run again.

**Without a language model nothing is repaired**, and the cleaning parts of the app are grayed out. That includes the
Android app and the browser version.

## AI models

No model ships with the app. Get them under *Settings → AI Models & GPU*, or from the tour on the first launch.

| Language model | Needs | What leaves the app |
|---|---|---|
| **From Hugging Face** (default) | One click for a suggested model, or search for any GGUF model. 1.1 to 2.7 GB for the suggested ones. | Nothing |
| **Model server** | [Ollama](https://ollama.com), LM Studio or another server with the OpenAI chat API | Nothing leaves your machine, unless you enter another machine's address |
| **Claude** | `ant auth login   # or set ANTHROPIC_API_KEY`, ant CLI: https://platform.claude.com/docs/en/cli-sdks-libraries/cli/quickstart | Column names, example values and suspicious values of each table go to the Claude API, billed to your account. The default model, Claude Opus 5.6, needs 30-day data retention. If it declines a request, the API retries with another Claude model. |

A **Hugging Face token** is optional. It raises the download limits and opens models that need permission. It is kept in
your system's credential store.

If the computer has a **dedicated graphics card**, the same page offers to run the models on it, with CUDA (NVIDIA) or
Vulkan (NVIDIA, AMD and Intel). On a GTX 1050 Ti with 4 GB, Qwen3.5 2B read a table at about 860 tokens per second
with CUDA and 360 with Vulkan, against about 70 on the four-core processor beside it. Vulkan is a 31 MB download, CUDA
781 MB. The search for column rules stays on the processor, where it was faster.

## Workspaces

Work on several datasets at once. Each tab is a separate workspace with its own files, pipeline and results, and a run keeps going in the background while you use another tab or open a new one.

- `Ctrl/Cmd+T` opens a workspace (you name it first), `Ctrl/Cmd+W` closes one, `Ctrl+Tab` switches.
- Rename with the pencil button, a double-click, `F2` or the right-click menu; give a tab a colour with its dot.
- Closing a workspace with work in it asks first, in the app, and stops its run. Closing the last one asks for the name of the workspace that replaces it.
- Pressing **Output** while a run is in progress opens its results as soon as it finishes.

Workspaces live as long as the app is open; use **Save** to keep a pipeline.

## Request box

Type a request such as *"Can you pls convert it to 1NF"* in the bar above the canvas (`Ctrl/Cmd+K` focuses it). DBE<sub>2</sub> shows the pipeline it would build, highlights the steps you named, adds the ones they need, shows the SQL system you asked for, and you press **Apply**, **Apply & Run** or **Cancel**. **Undo last build** restores the previous canvas in one step.

Exact keywords are matched first; a small sentence-embedding model (all-MiniLM-L6-v2, int8, 23 MB, Apache-2.0) bundled in the installer handles paraphrases. It runs inside the app (natively on desktop and Android, on WebAssembly in the browser), so your sentence never leaves the machine. Accuracy: [docs/EVALUATION.md](docs/EVALUATION.md).

## Naming new tables

Normalization creates tables that your files did not have. The toolbar switch decides how they are named, for every workspace:

- **Language model** (default): the model chosen in Settings suggests names from the column names only, never from cell values. They are marked *suggested*. Without a model, key names are used.
- **From the key columns**: `region_code` → *Region*, `order_id, line_no` → *Order Line*. Marked *from key*.

Either way you can rename a table on the Output page; DBE<sub>2</sub> remembers your name for those columns on later runs.

## Scalability

Measured with the native engine, all 19 operations, on a four-core laptop:

| Input | Rows | Columns | Time | Peak memory |
|---|---|---|---|---|
| Nine related files (retail export) | 431,991 | 891 | 55 s (115 s on one core) | 7.8 GB |
| One table | 999,999 | 9 | 16 s | 1.4 GB |
| One table | 9,999 | 999 | 23 s | 1.8 GB |

What makes this possible: dependencies are mined on a sample and validated on all rows; a nearly unique column (and every set containing it) is not used as a determinant, since two unrelated measures together are a key only by accident; keys are enumerated without trying every subset of columns; files are analysed in parallel, largest first, within a memory budget (half of the available memory by default); short text is stored inside each cell, so splitting tables copies no strings. The result does not depend on the number of threads.

Reproduce it with the bundled generator, which writes a deterministic retail export (nine denormalized tables of 99 columns that copy facts such as a city and its region, linked by nine foreign keys):

```bash
cargo run --release -p dbe2-core --example demo_data -- demo                       # the nine files
cargo run --release -p dbe2-core --example demo_data -- demo --single 999999 9      # one wide or long table
cargo run --release -p dbe2-core --example bench -- demo/*.csv                       # time and peak memory
```

Details and limits are in [docs/EVALUATION.md](docs/EVALUATION.md). Dependencies are those that hold on your data: on wide tables some are coincidental (customer, employee and date together may identify an order), and they appear in the report as such.

## Command line

The same engine runs without the window:

```bash
bun run cli analyze data/orders.csv data/customers.csv --out out/ --dialect postgresql --json
```

Options: `--out`, `--dialect` (`postgresql`, `mysql`, `sqlite`, `ansi`), `--ops "FD Miner,3NF"`, `--max-lhs`, `--json`, `--verbose`.
`bun run bench` scores key, foreign-key and relation recovery on ground-truth schemas, and `bun run bench:nl` scores the request box.

## Quality

DBE<sub>2</sub> is evaluated against the ISO/IEC 25010 product quality model of the SQuaRE (ISO/IEC 25000) series; [docs/QUALITY.md](docs/QUALITY.md) records the requirement, the evidence and the limits for every characteristic. This is a self-assessment, not a certification.

| Command | What it checks |
|---|---|
| `bun run quality` | typecheck, lint, all frontend and Rust tests, production-dependency audit |
| `bun run test` / `bun run test:rust` | the frontend and the Rust test suites |
| `bun run audit:a11y` | WCAG 2.1 AA with axe-core on every page, light and dark |
| `bun run audit:design` | design-rule consistency (type, buttons, cards, radii) |

## Architecture at a glance

```
┌──────────────────────────── WebView (UI only) ─────────────────────────────┐
│  React + TypeScript + Tailwind CSS + React Flow                            │
│  ├─ Workspaces: pipeline canvas, request box, operation palette            │
│  └─ Output pages (diagrams, SQL, reports); on-device models in workers     │
└──────────────────────────────────┬─────────────────────────────────────────┘
                                   │ Tauri commands (desktop) / WebAssembly (browser, CLI)
┌──────────────────────────────────▼─────────────────────────────────────────┐
│  Rust engine (crates/dbe2-core): tabular input · cleaning ·              │
│  FD mining · keys · 1NF to 4NF · chase and preservation checks ·          │
│  cross-file foreign keys · schema · ERD · SQL · reports                    │
│  parallel per file (native) · memory budget · compact results              │
└────────────────────────────────────────────────────────────────────────────┘
```

All computation is in Rust; TypeScript only drives the interface. Read the full story in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

## Project structure

```
dbe2/
├── src/                  # React frontend (UI only)
│   ├── components/       # Canvas nodes, dialogs, panels, output views
│   ├── hooks/            # Workspace tabs, workflow graph, runs, naming switch
│   ├── engine/           # Bridge to the Rust engine (WebAssembly loader, JSON calls)
│   ├── services/         # Thin APIs over the engine, request-box resolver, naming model
│   ├── workers/          # Web Workers: engine, embedding model, naming model
│   ├── config/           # Operation registry
│   └── utils/            # Pure helpers (validation, edge rules, result cache)
├── crates/
│   ├── dbe2-core/      # The Rust engine; examples/ holds the bench and demo-data generator
│   └── dbe2-wasm/      # WebAssembly bindings of the engine
├── src-tauri/            # Desktop shell: window, CSP, native engine commands
├── scripts/              # CLI, benchmarks, accessibility and design audits
├── docs/                 # Architecture, design, evaluation, quality, releasing
└── .github/              # CI, release automation, issue/PR templates
```

| Document | Contents |
|---|---|
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | Structure, data flow, algorithms, parallelism and memory |
| [EVALUATION.md](docs/EVALUATION.md) | Key, foreign-key and relation recovery; request-box accuracy; scalability |
| [QUALITY.md](docs/QUALITY.md) | ISO/IEC 25010 self-assessment and how to re-run it |
| [DESIGN.md](docs/DESIGN.md) | Interface design rules |
| [RELEASING.md](docs/RELEASING.md) | How a release is cut |
| [CHANGELOG.md](CHANGELOG.md) | What changed in each version |

## Contributing

Contributions are welcome: code, docs, bug reports, feature ideas. See [`CONTRIBUTING.md`](CONTRIBUTING.md) to get started. Good first issues are labeled [`good first issue`](https://github.com/monks-lab/dbe2/labels/good%20first%20issue).

Please read our [`Code of Conduct`](CODE_OF_CONDUCT.md): be kind, be constructive.

## Security

Found a vulnerability? Please follow our [security policy](SECURITY.md) and report privately; do not open a public issue.

## License

[MIT](LICENSE) © Miskatul Anwar

---

<div align="center">

If DBE<sub>2</sub> saves you time, please consider starring the repo to help others discover the project.

[Report Bug](https://github.com/monks-lab/dbe2/issues/new?template=bug_report.yml) · [Request Feature](https://github.com/monks-lab/dbe2/issues/new?template=feature_request.yml)

</div>
