// Collect the notices of the exact dependencies resolved for this build.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { execFileSync } from "node:child_process";
const packages = new Map(),
  texts = new Map();
function read(dir, name) {
  return fs
    .readFileSync(path.join(dir, name), "utf8")
    .replace(/\r\n/g, "\n")
    .trim();
}
function record(id, info, dir) {
  if (packages.has(id)) return;
  packages.set(id, info);
  if (!dir) return;
  for (const file of fs
    .readdirSync(dir)
    .filter((x) =>
      /^(licenses?|licences?|unlicense|copying|notice|ofl|copyright)([-_.].*)?$/i.test(
        x,
      ),
    )) {
    if (!fs.statSync(path.join(dir, file)).isFile()) continue;
    const text = read(dir, file);
    if (!text || text.includes("\0")) continue;
    if (!texts.has(text)) texts.set(text, new Set());
    texts.get(text).add(id);
  }
}
function collect(dir) {
  const pkg = JSON.parse(read(dir, "package.json"));
  const id = pkg.name + "@" + pkg.version;
  if (packages.has(id)) return;
  if (pkg.name !== "black-core")
    record(
      id,
      (pkg.license || "") + " https://www.npmjs.com/package/" + pkg.name,
      dir,
    );
  for (const dep of Object.keys(pkg.dependencies || {})) {
    let current = dir;
    while (current !== path.dirname(current)) {
      const folder = path.join(current, "node_modules", dep);
      if (fs.existsSync(path.join(folder, "package.json"))) {
        collect(fs.realpathSync(folder));
        break;
      }
      current = path.dirname(current);
    }
  }
}
collect(process.cwd());
const registry = path.join(
  process.env.CARGO_HOME || path.join(os.homedir(), ".cargo"),
  "registry",
  "src",
);
const sources = fs.readdirSync(registry).map((dir) => path.join(registry, dir));
const tree = execFileSync(
  "cargo",
  [
    "tree",
    "--locked",
    "--offline",
    "--prefix",
    "none",
    "--edges",
    "normal",
    "--manifest-path",
    "src-tauri/Cargo.toml",
    "--format",
    "{p}|{l}|{r}",
  ],
  { encoding: "utf8" },
);
for (const line of tree.split(/\r?\n/)) {
  const [name, license, url] = line.replace(/ \(\*\)$/, "").split("|");
  const match = /^(\S+) v(\S+)/.exec(name);
  if (!match || match[1] === "black-core") continue;
  const id = match[1] + "-" + match[2];
  const dir = sources
    .map((src) => path.join(src, id))
    .find((p) => fs.existsSync(p));
  record(
    id,
    (license || "") + " " + (url || "https://crates.io/crates/" + match[1]),
    dir,
  );
}
const lines = [
  "Black Core — сторонние библиотеки интерфейса и приложения",
  "",
  ...Array.from(packages)
    .sort()
    .map(([id, line]) => id + "  " + line),
];
for (const [text, ids] of texts)
  lines.push("", "=".repeat(70), [...ids].join(", "), "", text);
fs.mkdirSync("runtime/licenses", { recursive: true });
fs.writeFileSync(
  "runtime/licenses/BlackCore-dependencies.txt",
  lines.join("\r\n"),
);
console.log(packages.size + " packages, " + texts.size + " unique notices");
