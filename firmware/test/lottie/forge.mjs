// Drives LottieForge (the page, unmodified) in headless Chromium over CDP:
// loads a GIF, sets the vectorise controls, and saves the Lottie JSON it builds.
// usage: node forge.mjs <index.html> <in.gif> <out.json> key=value...
//   keys: w h colors tol omit blur frames fps seq(flipbook|smart) dedupe(0|1) prec pal engine
import { spawn } from "node:child_process";
import { writeFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const [page, gif, out, ...kv] = process.argv.slice(2);
const opt = { w: 320, h: 240, colors: 16, tol: 1.0, omit: 8, blur: 0, frames: 90, fps: 30, seq: "smart", dedupe: 0, prec: 1 };
for (const a of kv) { const [k, v] = a.split("="); opt[k] = isNaN(+v) ? v : +v; }

const port = 9300 + Math.floor(Math.random() * 500);
const profile = mkdtempSync(join(tmpdir(), "forge-"));
const chrome = spawn("chromium", ["--headless=new", `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`,
  "--no-first-run", "--disable-gpu", "--window-size=1600,1000", "about:blank"], { stdio: "ignore" });
const sleep = ms => new Promise(r => setTimeout(r, ms));

async function target() {
  for (let i = 0; i < 80; i++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
      const t = list.find(x => x.type === "page");
      if (t) return t.webSocketDebuggerUrl;
    } catch { /* not up yet */ }
    await sleep(250);
  }
  throw new Error("chromium did not start");
}

let ws, id = 0;
const pending = new Map();
function send(method, params = {}) {
  return new Promise((res, rej) => {
    const n = ++id;
    pending.set(n, { res, rej });
    ws.send(JSON.stringify({ id: n, method, params }));
  });
}
async function evaluate(expression, awaitPromise = false) {
  const r = await send("Runtime.evaluate", { expression, awaitPromise, returnByValue: true });
  if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails).slice(0, 600));
  return r.result.value;
}

try {
  ws = new WebSocket(await target());
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
  ws.onmessage = ev => {
    const m = JSON.parse(ev.data);
    if (m.id && pending.has(m.id)) {
      const p = pending.get(m.id); pending.delete(m.id);
      m.error ? p.rej(new Error(JSON.stringify(m.error))) : p.res(m.result);
    }
  };
  await send("Page.enable");
  await send("Runtime.enable");
  await send("DOM.enable");
  await send("Page.navigate", { url: "file://" + resolve(page) });
  for (let i = 0; i < 120; i++) {
    if (await evaluate("document.readyState === 'complete' && typeof STATE === 'object' && typeof handleUploadedFiles === 'function'").catch(() => false)) break;
    await sleep(250);
  }
  await sleep(1500); // the page loads and traces its own sample first
  await evaluate(`(() => {
    const set = (id, v) => { const e = document.getElementById(id); if (e) e.value = v; };
    set("canvasW", ${opt.w}); set("canvasH", ${opt.h});
    set("colsRange", ${opt.colors}); set("tolRange", ${opt.tol}); set("omitRange", ${opt.omit});
    set("blurRange", ${opt.blur}); set("maxFramesRange", ${opt.frames}); set("fpsSelect", ${opt.fps});
    set("precSelect", ${opt.prec});
    ${opt.pal ? `set("palModeSelect", ${JSON.stringify(opt.pal)});` : ""}
    ${opt.engine ? `STATE.engine = ${JSON.stringify(opt.engine)};` : ""}
    document.getElementById("rmbgCheck").checked = false;
    document.getElementById("strokeCheck").checked = false;
    document.getElementById("dedupeCheck").checked = ${opt.dedupe ? "true" : "false"};
    document.getElementById("stripCheck").checked = true;
    STATE.seqMode = ${JSON.stringify(opt.seq)};
    window.__done = false; window.__err = null;
    return document.getElementById("fpsSelect").value + "/" + document.getElementById("colsRange").value;
  })()`);
  const doc = await send("DOM.getDocument");
  const node = await send("DOM.querySelector", { nodeId: doc.root.nodeId, selector: "#fileIn" });
  // Call the page's own loader with the file the input now holds, so we know when it ends.
  await send("DOM.setFileInputFiles", { nodeId: node.nodeId, files: [resolve(gif)] });
  const t0 = Date.now();
  await evaluate(`(async () => {
    try { await handleUploadedFiles(document.getElementById("fileIn").files); } catch (e) { window.__err = String(e && e.stack || e); }
    window.__done = true;
  })(); 0`);
  for (;;) {
    if (await evaluate("window.__done === true")) break;
    if (Date.now() - t0 > 900000) throw new Error("timeout");
    await sleep(500);
  }
  const err = await evaluate("window.__err");
  if (err) throw new Error(err);
  const info = await evaluate(`JSON.stringify({ frames: STATE.frames.length, traced: STATE.tracedFrames.length,
    items: STATE.tracedFrames.map(t => t.items.length), palette: STATE.palette.length, json: STATE.lottieJson.length,
    w: STATE.lottieData && STATE.lottieData.w, h: STATE.lottieData && STATE.lottieData.h, op: STATE.lottieData && STATE.lottieData.op,
    fr: STATE.lottieData && STATE.lottieData.fr, layers: STATE.lottieData && STATE.lottieData.layers.length, kind: STATE.sourceKind })`);
  const meta = JSON.parse(info);
  let json = "";
  const CH = 4_000_000;
  for (let o = 0; o < meta.json; o += CH) json += await evaluate(`STATE.lottieJson.slice(${o}, ${o + CH})`);
  writeFileSync(out, json);
  const items = meta.items;
  console.log(JSON.stringify({ ...opt, ms: Date.now() - t0, frames: meta.frames, layers: meta.layers, palette: meta.palette,
    w: meta.w, h: meta.h, op: meta.op, fr: meta.fr, jsonBytes: json.length,
    itemsMin: Math.min(...items), itemsMax: Math.max(...items), itemsAvg: Math.round(items.reduce((a, b) => a + b, 0) / items.length) }));
} catch (e) {
  console.error("FAILED:", e.message);
  process.exitCode = 1;
} finally {
  try { ws && ws.close(); } catch { /* ignore */ }
  chrome.kill();
  await sleep(300);
  try { rmSync(profile, { recursive: true, force: true }); } catch { /* ignore */ }
}
