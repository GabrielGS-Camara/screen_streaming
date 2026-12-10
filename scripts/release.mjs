// Builds the signed installer and, unless --build-only, publishes it as a
// GitHub Release that every installed copy of the app finds on its own
// ("Nova versão disponível" → Atualizar agora).
//
//   npm run build                       só gera o instalador (assinado)
//   npm run release -- "O que mudou"    gera e publica a versão no GitHub
//
// Before a release: change the version (package.json, package-lock.json,
// src-tauri/tauri.conf.json, src-tauri/Cargo.toml), commit and push to main.
//
// The private signing key lives OUTSIDE the repo, by default in
// %USERPROFILE%\.tauri\screen-sharing.key (TAURI_SIGNING_PRIVATE_KEY_PATH
// overrides it). Its public half is plugins.updater.pubkey in
// tauri.conf.json: an update only installs if it was signed with this key.
// Losing the key means installed copies can no longer update themselves.

import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const REPO = "GabrielGS-Camara/screen_streaming";
// One stable asset name: releases/latest/download/<ASSET> is a permanent
// "download the newest version" link to give new users.
const ASSET = "Screen-Sharing-Setup.exe";

const buildOnly = process.argv.includes("--build-only");
const notes = process.argv.slice(2).filter((a) => !a.startsWith("--")).join(" ").trim() || "Melhorias e correções.";

const conf = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));
const { version, productName } = conf;
const tag = `v${version}`;

function fail(message) {
  console.error(`\n✖ ${message}\n`);
  process.exit(1);
}

function run(cmd, args, opts = {}) {
  const r = spawnSync(cmd, args, { stdio: "inherit", ...opts });
  if (r.status !== 0) fail(`Falhou: ${cmd} ${args.join(" ")}`);
}

function output(cmd, args) {
  const r = spawnSync(cmd, args, { encoding: "utf8" });
  return r.status === 0 ? r.stdout.trim() : null;
}

const keyPath = process.env.TAURI_SIGNING_PRIVATE_KEY_PATH || join(homedir(), ".tauri", "screen-sharing.key");
if (!existsSync(keyPath)) {
  fail(`Chave de assinatura não encontrada em ${keyPath}. Sem ela não dá para gerar atualizações.`);
}

if (!buildOnly) {
  if (output("git", ["status", "--porcelain"])) fail("Há alterações sem commit. Faça o commit e o push antes de lançar.");
  output("git", ["fetch", "-q", "origin", "main"]);
  if (output("git", ["rev-parse", "HEAD"]) !== output("git", ["rev-parse", "origin/main"])) {
    fail("A main local e a do GitHub estão diferentes. Faça o push antes de lançar.");
  }
  if (spawnSync("gh", ["release", "view", tag, "--repo", REPO], { stdio: "ignore" }).status === 0) {
    fail(`A versão ${version} já foi lançada. Mude a versão antes de lançar de novo.`);
  }
}

run("npx", ["tauri", "build"], {
  shell: true,
  env: {
    ...process.env,
    TAURI_SIGNING_PRIVATE_KEY: readFileSync(keyPath, "utf8"),
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? "",
  },
});

const setup = join("src-tauri", "target", "release", "bundle", "nsis", `${productName}_${version}_x64-setup.exe`);
if (!existsSync(setup) || !existsSync(`${setup}.sig`)) fail(`Instalador ou assinatura não encontrados: ${setup}`);
console.log(`\n✔ Instalador: ${setup}`);
if (buildOnly) process.exit(0);

const outDir = join("src-tauri", "target", "release", "github-release");
mkdirSync(outDir, { recursive: true });
const asset = join(outDir, ASSET);
copyFileSync(setup, asset);
const manifest = join(outDir, "latest.json");
writeFileSync(
  manifest,
  JSON.stringify(
    {
      version,
      notes,
      pub_date: new Date().toISOString(),
      platforms: {
        "windows-x86_64": {
          signature: readFileSync(`${setup}.sig`, "utf8").trim(),
          url: `https://github.com/${REPO}/releases/download/${tag}/${ASSET}`,
        },
      },
    },
    null,
    2,
  ),
);

run("gh", [
  "release", "create", tag, asset, manifest,
  "--repo", REPO,
  "--target", "main",
  "--title", `${productName} ${version}`,
  "--notes", `${notes}\n\nPara instalar pela primeira vez, baixe **${ASSET}** abaixo. Quem já tem o app recebe esta versão sozinho.`,
]);

console.log(`\n✔ Versão ${version} publicada: https://github.com/${REPO}/releases/tag/${tag}`);
console.log(`  Link fixo para quem ainda não tem o app: https://github.com/${REPO}/releases/latest/download/${ASSET}\n`);
