// Merges the macOS results (results-macos.json, measured on the Mac) with this run's Windows results, writes results.json and results.html,
// and refuses to leave files that hold a machine name, user name, home path or token.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
const HERE = path.dirname(fileURLToPath(import.meta.url));
const out = path.resolve(process.argv[2] || "out");
const R = JSON.parse(fs.readFileSync(path.join(HERE, "results-macos.json"), "utf8"));
const wf = path.join(out, "results-windows.json");
if (fs.existsSync(wf)) R.windows = JSON.parse(fs.readFileSync(wf, "utf8"));
fs.writeFileSync(path.join(out, "results.json"), JSON.stringify(R, null, 1));
const g = spawnSync(process.execPath, [path.join(HERE, "gen_html.mjs"), path.join(out, "results.json"), path.join(out, "results.html")], { encoding: "utf8" });
console.log(g.stdout, g.stderr);
// privacy scan
const bad = [os.hostname(), os.userInfo().username, process.env.USERNAME, process.env.COMPUTERNAME, process.env.RUNNER_NAME, process.env.GITHUB_TOKEN, process.env.GITEA_TOKEN].filter((x) => x && x.length > 3);
const pats = [/\/Users\//, /C:\\\\?Users\\\\?/i, /ghp_[A-Za-z0-9]{20,}/, /Bearer\s+[A-Za-z0-9._-]{20,}/, ...bad.map((b) => new RegExp(b.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i"))];
let hit = null;
for (const f of ["results.json", "results.html", "results-windows.json"]) {
  const p = path.join(out, f); if (!fs.existsSync(p)) continue;
  const t = fs.readFileSync(p, "utf8");
  for (const re of pats) if (re.test(t)) hit = `${f} matches a private-data pattern`;
}
if (hit) { for (const f of ["results.json", "results.html", "results-windows.json"]) fs.rmSync(path.join(out, f), { force: true }); fs.writeFileSync(path.join(out, "NOT-UPLOADED.txt"), hit + "\n"); console.log("::error::" + hit); process.exit(3); }
process.exit(g.status || 0);
