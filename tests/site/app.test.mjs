import { test, vi } from "vitest";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { setTimeout } from "node:timers";
import { URL } from "node:url";
import { JSDOM } from "jsdom";

const read = (page) =>
  readFileSync(new URL(`../../site/${page}`, import.meta.url), "utf8");
const url = (name) =>
  `https://github.com/monks-lab/dbe2/releases/download/v6.0.0/${name}`;
const release = {
  tag_name: "v6.0.0",
  html_url: "https://github.com/monks-lab/dbe2/releases/tag/v6.0.0",
  published_at: "2026-11-14T12:00:00Z",
  assets: [
    "DBE2_6.0.0_x64-setup.exe",
    "DBE2_6.0.0_aarch64.dmg",
    "DBE2_6.0.0_x64.dmg",
    "DBE2_6.0.0_amd64.AppImage",
    "DBE2_6.0.0_amd64.deb",
  ].map((name) => ({
    name,
    browser_download_url: url(name),
    size: 200_000_000,
    digest: `sha256:${"a".repeat(64)}`,
  })),
};

async function mount(page, platform, responder) {
  const dom = new JSDOM(read(page), { url: `https://example.test/${page}` });
  Object.defineProperty(dom.window.navigator, "platform", {
    configurable: true,
    value: platform,
  });
  // jsdom's own user agent names the machine that runs the tests.
  Object.defineProperty(dom.window.navigator, "userAgent", {
    configurable: true,
    value: `Mozilla/5.0 (${platform})`,
  });
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: dom.window.navigator,
  });
  globalThis.document = dom.window.document;
  globalThis.window = dom.window;
  globalThis.location = dom.window.location;
  globalThis.fetch =
    typeof responder === "function" ? responder : async () => responder;
  vi.resetModules();
  await import("../../site/app.js");
  await new Promise((resolve) => setTimeout(resolve, 10));
  return dom;
}

const ok = { ok: true, json: async () => release };

test("home shows no release panel, makes no release lookup, and adapts the install CTA to the visitor OS", async () => {
  let calls = 0;
  const dom = await mount("index.html", "Win32", async () => {
    calls += 1;
    return ok;
  });
  const document = dom.window.document;
  assert.equal(document.querySelector(".release-panel"), null);
  assert.equal(calls, 0);
  assert.equal(
    document.querySelector("#hero-cta").getAttribute("href"),
    "install/windows.html",
  );
  assert.equal(
    document.querySelector("#hero-cta-label").textContent,
    "Install for Windows",
  );
  assert.equal(document.querySelector("#hero-cta-all").hidden, false);
  dom.window.close();
});

test("install index badges the visitor's detected OS", async () => {
  const dom = await mount("install/index.html", "Linux x86_64", ok);
  const document = dom.window.document;
  assert.equal(
    document.querySelector('.os-index-row[data-system="linux"] .os-index-badge')
      ?.textContent,
    "This device",
  );
  assert.equal(document.querySelectorAll(".os-index-badge").length, 1);
  dom.window.close();
});

test("an install guide lists that system's installers whatever the visitor runs", async () => {
  const dom = await mount("install/linux.html", "Win32", ok);
  const document = dom.window.document;
  const target = document.querySelector("#os-installers");
  assert.equal(target.dataset.system, "linux");
  assert.deepEqual(
    [...target.querySelectorAll(".installer-card a")].map((a) => a.href),
    [url("DBE2_6.0.0_amd64.AppImage"), url("DBE2_6.0.0_amd64.deb")],
  );
  assert.equal(document.querySelectorAll(".install-cmd .cmd-copy").length, 4);
  // Each row carries its checksum: shortened on screen, whole in the tooltip.
  const hashes = [...target.querySelectorAll(".installer-hash code")];
  assert.equal(hashes.length, 2);
  assert.equal(hashes[0].title, "a".repeat(64));
  assert.match(document.querySelector(".verify-note").textContent, /sha256sum/);
  assert.equal(
    document.querySelector('.topbar-nav [aria-current="page"]').textContent,
    "Install",
  );
  dom.window.close();
});

test("provides the GitHub fallback on API failure", async () => {
  const dom = await mount("install/windows.html", "Win32", { ok: false, status: 403 });
  const document = dom.window.document;
  assert.match(
    document.querySelector("#loading-state").textContent,
    /limiting release lookups/,
  );
  assert.equal(
    document.querySelector("#release-link").href,
    "https://github.com/monks-lab/dbe2/releases/latest",
  );
  assert.equal(document.querySelector("#release-content").hidden, true);
  dom.window.close();
});

test("toggles between light and dark themes and persists the choice", async () => {
  const dom = await mount("index.html", "Win32", ok);
  const document = dom.window.document;
  const toggle = document.querySelector("#theme-toggle");
  const meta = document.querySelector('meta[name="theme-color"]');

  assert.equal(document.documentElement.dataset.theme, "light");
  assert.equal(toggle.getAttribute("aria-pressed"), "false");
  assert.equal(meta.getAttribute("content"), "#fafafa");

  toggle.click();
  assert.equal(document.documentElement.dataset.theme, "dark");
  assert.equal(toggle.getAttribute("aria-pressed"), "true");
  assert.equal(meta.getAttribute("content"), "#09090b");
  assert.equal(dom.window.localStorage.getItem("dbe2.theme"), "dark");

  toggle.click();
  assert.equal(document.documentElement.dataset.theme, "light");
  assert.equal(dom.window.localStorage.getItem("dbe2.theme"), "light");
  dom.window.close();
});

test("falls back to static release.json on GitHub 403", async () => {
  const dom = await mount("install/macos.html", "Linux x86_64", async (reqUrl) => {
    if (String(reqUrl).includes("api.github.com")) return { ok: false, status: 403 };
    if (String(reqUrl).includes("release.json")) return ok;
    return { ok: false, status: 404 };
  });
  const document = dom.window.document;
  assert.equal(document.querySelector("#release-version").textContent, "6.0.0");
  assert.equal(document.querySelectorAll("#os-installers .installer-card").length, 2);
  dom.window.close();
});

test("every page links to the others with the same nav", () => {
  for (const page of [
    "index.html",
    "install/index.html",
    "install/windows.html",
    "install/macos.html",
    "install/linux.html",
    "install/android.html",
  ]) {
    const document = new JSDOM(read(page)).window.document;
    const nav = [...document.querySelectorAll(".topbar-nav a")].map((a) =>
      a.textContent.trim(),
    );
    assert.deepEqual(nav, ["Home", "Install"], page);
    assert.equal(document.querySelectorAll('.topbar-nav [aria-current="page"]').length, 1, page);
  }
});
