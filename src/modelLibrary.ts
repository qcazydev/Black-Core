import { rpc, type LocalModel } from "./api";

export type Scan = {
  dir: string;
  models: LocalModel[];
  rejected?: { path: string; error: string }[];
};

export type LibraryFolders = {
  standard: string;
  dirs: string[];
  problems: string[];
};

export const pathKey = (path: string) =>
  path.replaceAll("/", "\\").replace(/\\+$/, "").toLowerCase();

export const mergeModels = (old: LocalModel[], items: LocalModel[]) =>
  Array.from(
    new Map([...old, ...items].map((m) => [pathKey(m.path), m])).values(),
  );

export function linked(dirs: string[], standard: string) {
  const keys = new Set([pathKey(standard)]);
  return dirs.filter((dir) => {
    const key = pathKey(dir);
    if (!key || keys.has(key)) return false;
    keys.add(key);
    return true;
  });
}

export async function scanFolders(dirs: string[]) {
  const problems: string[] = [];
  const found: LocalModel[] = [];
  let standard = "";
  // Scan one directory at a time so a large library cannot launch hundreds of readers.
  for (const dir of [undefined, ...dirs]) {
    if (dir && pathKey(dir) === pathKey(standard)) continue;
    try {
      const result = await rpc<Scan>("engine.scan", { dir, watch: true });
      if (!dir) standard = result.dir;
      for (const m of result.models)
        found.push({ ...m, sourceDir: result.dir });
      for (const skipped of result.rejected || []) {
        const name = skipped.path.split(/[\\/]/).pop();
        problems.push(`${name} — ${skipped.error}`);
      }
    } catch (e) {
      problems.push(`${dir || "Папка моделей"} — ${String(e)}`);
    }
  }
  return { standard, dirs: linked(dirs, standard), problems, found };
}

export function syncModels(
  old: LocalModel[],
  found: LocalModel[],
  hidden: string[],
  inUse?: string | null,
) {
  const ignored = new Set(hidden.map(pathKey));
  const missing =
    inUse && !found.some((m) => pathKey(m.path) === pathKey(inUse));
  const manual = old.filter(
    (m) => !m.sourceDir || (missing && m.path === inUse),
  );
  return mergeModels(manual, found).filter(
    (m) => !ignored.has(pathKey(m.path)),
  );
}
