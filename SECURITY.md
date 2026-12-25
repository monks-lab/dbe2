# Security Policy

## Supported versions

| Version | Supported |
| --- | --- |
| latest release | ✅ |
| older releases | ❌ (please update) |

## Reporting a vulnerability

We take security seriously. If you discover a vulnerability in DBE<sub>2</sub>, please
**do not open a public GitHub issue**.

Instead, report it privately via
[GitHub private vulnerability reporting](https://github.com/monks-lab/dbe2/security/advisories/new)
or email **miskatul.anwar.csecu@gmail.com** with:

1. A description of the vulnerability and its impact
2. Step-by-step reproduction instructions or a PoC
3. Affected version(s) and platform(s)
4. Any suggested mitigation

You will receive an acknowledgment within **72 hours**. We aim to triage within a
week and will keep you informed throughout the fix and disclosure process.
Credit is given to reporters unless anonymity is requested.

## Scope notes

DBE<sub>2</sub> analyses files locally; if the user chooses Claude or a remote model server, table samples are sent to it (see below). Areas of particular interest:

- The Tauri IPC surface (`src-tauri/src/*.rs` commands) — input validation on file contents passed from the WebView
- Workflow state import/export (`*.json` files loaded into the app)
- CSP and capability configuration in `src-tauri/tauri.conf.json`

## Known design boundaries

- All analysis runs on the local machine. The desktop app makes these requests: the update check; Hugging Face and GitHub
  when the user searches for or downloads a model (`src-tauri/src/models`); and the language model chosen in Settings.
  Downloaded models run on this computer. A model server is contacted at the address in Settings, a loopback address by
  default, and the Claude API only if the user chooses it. A model gets column names, example values and suspicious
  values, never whole files.
- Downloads must match a SHA-256: built in for the model engine and the suggested models, listed by Hugging Face for
  others. Models are GGUF files, which hold no code, but a flaw in llama.cpp's reader could be exploited by a hostile
  file, so choose publishers you trust. The engine runs as a separate process on 127.0.0.1, behind a random key.
- The Hugging Face token is optional. It is kept in the system's credential store, sent only to huggingface.co, and never
  logged, exported or shown again. The app does not read, show or store Claude credentials; the Claude SDK takes them from
  the environment or the `ant` profile.
- Cell values are untrusted input to the model. Its tools only read the table and record decisions about it; the engine
  checks each one (`crates/dbe2-core/src/agent.rs`). It cannot reach files, the network or other programs.
- CSV parsing is bound-checked, but extremely large/malformed files can exhaust memory; the app is designed for typical tabular datasets rather than adversarial inputs.
