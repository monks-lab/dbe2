// Copies the ONNX WebAssembly runtime from node_modules into public/ort so the
// installer carries it (no CDN). The embedding model itself is committed under
// public/models. Runs before `dev`, `build` and `tauri` via package.json pre-scripts.
import { copyFileSync, existsSync, mkdirSync, readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';

const FILES = ['ort-wasm-simd-threaded.mjs', 'ort-wasm-simd-threaded.wasm'];
const src = 'node_modules/onnxruntime-web/dist';
mkdirSync('public/ort', { recursive: true });
for (const f of FILES) {
  if (!existsSync(`${src}/${f}`)) {
    console.error(`missing ${src}/${f}; run bun install`);
    process.exit(1);
  }
  copyFileSync(`${src}/${f}`, `public/ort/${f}`);
}

const MODEL = 'public/models/Xenova/all-MiniLM-L6-v2/onnx/model_quantized.onnx';
const SHA256 = 'afdb6f1a0e45b715d0bb9b11772f032c399babd23bfc31fed1c170afc848bdb1';
if (!existsSync(MODEL)) {
  console.error(`missing ${MODEL}`);
  process.exit(1);
}
const got = createHash('sha256').update(readFileSync(MODEL)).digest('hex');
if (got !== SHA256) {
  console.error(`model checksum mismatch: ${got}`);
  process.exit(1);
}

// Language models are not bundled: the desktop app downloads the one the user picks (src-tauri/src/models).
// Set DBE2_WEB_NAMING_MODEL=1 to fetch a small naming model for pure-browser builds.
import { mkdirSync as mk, createWriteStream, renameSync, statSync } from 'node:fs';
import { createReadStream } from 'node:fs';
import { pipeline as pipe } from 'node:stream/promises';
import { Readable } from 'node:stream';

const WEB_NAMING_REPO = 'HuggingFaceTB/SmolLM2-360M-Instruct';
const WEB_NAMING_DIR = `public/models/${WEB_NAMING_REPO}`;
const WEB_NAMING_FILES = {
  'config.json': '224f72354f10d617a359cc82ad15a3c96e866b9b2ffadb81997eeea9e88e22ee',
  'generation_config.json': '87b916edaaab66b3899b9d0dd0752727dff6666686da0504d89ae0a6e055a013',
  'tokenizer.json': '9ca9acddb6525a194ec8ac7a87f24fbba7232a9a15ffa1af0c1224fcd888e47c',
  'tokenizer_config.json': '4ec77d44f62efeb38d7e044a1db318f6a939438425312dfa333b8382dbad98df',
  'special_tokens_map.json': '2b7379f3ae813529281a5c602bc5a11c1d4e0a99107aaa597fe936c1e813ca52',
  'onnx/model_q4.onnx': 'a4ffda96e65beafc6f6cef0cbcf9fdc1cbdd79c230906bf3897d190547c7a596',
};

const sha = file =>
  new Promise((resolve, reject) => {
    const h = createHash('sha256');
    createReadStream(file).on('data', d => h.update(d)).on('end', () => resolve(h.digest('hex'))).on('error', reject);
  });

async function fetchVerified(url, dest, want, label) {
  if (existsSync(dest) && (await sha(dest)) === want) return;
  mk(dest.slice(0, dest.lastIndexOf('/')), { recursive: true });
  console.log(`fetching ${label}`);
  const res = await fetch(url);
  if (!res.ok || !res.body) throw new Error(`${label}: HTTP ${res.status}`);
  const tmp = `${dest}.part`;
  await pipe(Readable.fromWeb(res.body), createWriteStream(tmp));
  const got = await sha(tmp);
  if (got !== want) throw new Error(`${label}: checksum mismatch (${got})`);
  renameSync(tmp, dest);
  console.log(`  ok, ${(statSync(dest).size / 1e6).toFixed(1)} MB`);
}

async function ensureWebNamingModel() {
  for (const [name, want] of Object.entries(WEB_NAMING_FILES)) {
    await fetchVerified(
      `https://huggingface.co/${WEB_NAMING_REPO}/resolve/main/${name}`,
      `${WEB_NAMING_DIR}/${name}`,
      want,
      `${WEB_NAMING_REPO}/${name}`,
    );
  }
}

// ---- Native Rust sentence-embedding model (all-MiniLM-L6-v2, fp32 safetensors, Apache-2.0) ------------------------
// About 91 MB, fetched once at a pinned revision and ignored by git. Loaded by Candle in `src-tauri/src/embed_model.rs`
// on desktop and Android; the config and tokenizer are copied from the committed web copy so both runtimes tokenize
// identically. Without it, natural-language requests use keywords only. NF_REQUIRE_NAMING_MODEL=1 makes it mandatory.
const NATIVE_EMBED_DIR = 'src-tauri/resources/models/all-minilm-l6-v2';
const NATIVE_EMBED_REV = '1110a243fdf4706b3f48f1d95db1a4f5529b4d41';
const NATIVE_EMBED_SHA256 = '53aa51172d142c89d9012cce15ae4d6cc0ca6895895114379cacb4fab128d9db';

async function ensureEmbeddingModel() {
  mk(NATIVE_EMBED_DIR, { recursive: true });
  for (const f of ['config.json', 'tokenizer.json']) {
    copyFileSync(`public/models/Xenova/all-MiniLM-L6-v2/${f}`, `${NATIVE_EMBED_DIR}/${f}`);
  }
  await fetchVerified(
    `https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2/resolve/${NATIVE_EMBED_REV}/model.safetensors`,
    `${NATIVE_EMBED_DIR}/model.safetensors`,
    NATIVE_EMBED_SHA256,
    'native/all-MiniLM-L6-v2/model.safetensors',
  );
}

const fetchOrWarn = async (fn, what, consequence) => {
  try {
    await fn();
  } catch (e) {
    const msg = `${what} unavailable: ${e.message}`;
    if (process.env.NF_REQUIRE_NAMING_MODEL === '1') {
      console.error(msg);
      process.exit(1);
    }
    console.warn(`${msg}\n  ${consequence} Re-run with network access to include the model.`);
  }
};

if (process.env.DBE2_WEB_NAMING_MODEL === '1') {
  await fetchOrWarn(ensureWebNamingModel, 'naming model', 'This build names tables from their key columns.');
}
if (process.env.DBE2_SKIP_NAMING_MODEL === '1') {
  console.log('[assets] skipping the native embedding model for a lightweight build');
} else {
  await fetchOrWarn(ensureEmbeddingModel, 'native embedding model', 'Natural-language requests use keywords only.');
}
