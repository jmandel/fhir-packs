// Enumerate Round 0 wire requests with the pinned upstream k6 request builders.
// Usage: node tools/enumerate_round0_requests.mjs /path/to/tx-benchmark > requests.ndjson
import { once } from "node:events";
import { copyFile, mkdir, mkdtemp, readdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

if (process.argv.length !== 3) throw new Error("Pass the upstream tx-benchmark checkout directory.");
const upstream = resolve(process.argv[2], "k6");
const work = await mkdtemp(join(tmpdir(), "round0-pools-"));
const originalRandom = Math.random;
try {
  // Keep the FHIR request and pool logic. Substitute just the k6 module loader and transport.
  await mkdir(join(work, "lib"));
  await writeFile(join(work, "package.json"), JSON.stringify({ type: "module" }));
  // LK05 configures its expected HTTP statuses during module initialization.
  const httpStub = join(work, "node_modules", "k6");
  await mkdir(httpStub, { recursive: true });
  await writeFile(join(httpStub, "package.json"), JSON.stringify({ type: "module", exports: { "./http": "./http.js" } }));
  await writeFile(join(httpStub, "http.js"), "export default { setResponseCallback() {}, expectedStatuses() {} };");
  await symlink(join(upstream, "pools"), join(work, "pools"));
  for (const name of ["fhir.js", "checks.js"]) {
    await copyFile(join(upstream, "lib", name), join(work, "lib", name));
  }
  await writeFile(join(work, "lib", "pool.js"), [
    'import { readFileSync } from "node:fs";',
    'export const loadPool = name => JSON.parse(readFileSync(new URL("../pools/" + name, import.meta.url)));',
  ].join("\n"));
  await writeFile(join(work, "lib", "runner.js"), [
    "export const runTest = config => config;",
    "export const options = {};",
    "export const handleSummary = () => {};",
  ].join("\n"));
  for (const group of ["FS", "LK", "VC", "EX", "SS", "CM"]) {
    await mkdir(join(work, group));
    for (const name of (await readdir(join(upstream, group))).filter(f => /^\w{2}\d{2}\.js$/.test(f)).sort()) {
      const id = name.slice(0, 4);
      const script = join(work, group, name);
      await copyFile(join(upstream, group, name), script);
      const { default: { pool, request } } = await import(pathToFileURL(script));
      const unique = new Map();
      for (const params of pool) {
        // In this upstream revision EX03 chooses uniformly between count=20 and count=100.
        for (const seed of id === "EX03" ? [0, 0.9999] : [0]) {
          Math.random = () => seed;
          const wire = request(params);
          const key = JSON.stringify(wire);
          if (!unique.has(key)) unique.set(key, { case: id, src: id + "-" + unique.size, wire, multiplicity: 0 });
          unique.get(key).multiplicity++;
        }
      }
      Math.random = originalRandom;
      for (const row of unique.values()) {
        if (!process.stdout.write(JSON.stringify(row) + "\n")) await once(process.stdout, "drain");
      }
    }
  }
} finally {
  Math.random = originalRandom;
  await rm(work, { recursive: true, force: true });
}
