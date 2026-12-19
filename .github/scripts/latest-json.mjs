// Monta o latest.json que os apps consultam para saber se há versão nova.
// Uso: node latest-json.mjs <pasta dos instaladores> <versão> <url de download>
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [dir, version, baseUrl] = process.argv.slice(2);
const files = readdirSync(dir);

// Plataforma do atualizador -> final do nome do arquivo que ela baixa.
const targets = {
  "linux-x86_64-appimage": "_amd64.AppImage",
  "linux-x86_64-deb": "_amd64.deb",
};

const platforms = {};
for (const [target, suffix] of Object.entries(targets)) {
  const found = files.filter((f) => f.endsWith(suffix));
  if (found.length !== 1) throw new Error(`${target}: esperava 1 arquivo *${suffix}, achei ${found.length}`);
  const [file] = found;
  platforms[target] = {
    url: `${baseUrl}/${encodeURIComponent(file)}`,
    signature: readFileSync(join(dir, `${file}.sig`), "utf8").trim(),
  };
}

const manifest = { version, pub_date: new Date().toISOString(), platforms };
writeFileSync(join(dir, "latest.json"), JSON.stringify(manifest, null, 2));
console.log(`latest.json ${version}: ${Object.keys(platforms).join(", ")}`);
