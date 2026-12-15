// Test tooling, not part of the extension: open code-server in headless Chrome,
// wait, optionally run JS in the page (e.g. a click), then save a screenshot.
// Usage: node run/shot.mjs <out.png> [seconds] [url] [js]
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const [out, secs = "25", url = "http://127.0.0.1:18080/?folder=/home/coder", js] = process.argv.slice(2);
const chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const port = 9333;
const proc = spawn(chrome, [
  "--headless=new", `--remote-debugging-port=${port}`, "--window-size=1400,850",
  `--user-data-dir=${mkdtempSync(join(tmpdir(), "spike-chrome-"))}`, "about:blank",
], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let targets;
for (let i = 0; i < 50 && !targets; i++) {
  await sleep(200);
  targets = await fetch(`http://127.0.0.1:${port}/json`).then((r) => r.json()).catch(() => null);
}
const page = targets.find((t) => t.type === "page");
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r));
let id = 0;
const pending = new Map();
ws.addEventListener("message", (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) pending.get(m.id)(m);
  if (m.method === "Runtime.consoleAPICalled") {
    console.log("console:", m.params.args.map((a) => a.value ?? a.description).join(" "));
  }
});
const send = (method, params = {}) =>
  new Promise((r) => { id += 1; pending.set(id, r); ws.send(JSON.stringify({ id, method, params })); });

await send("Runtime.enable");
await send("Page.enable");
await send("Page.navigate", { url });
await sleep(Number(secs) * 1000);
if (js) {
  const r = await send("Runtime.evaluate", { expression: js });
  console.log("eval:", JSON.stringify(r.result.result.value ?? r.result.result.description));
  await sleep(3000);
}
const shot = await send("Page.captureScreenshot", { format: "png" });
writeFileSync(out, Buffer.from(shot.result.data, "base64"));
console.log(`saved ${out}`);
ws.close();
proc.kill();
