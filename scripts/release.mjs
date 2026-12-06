// Publishes this build as the release installed copies update to: the
// signed NSIS installer plus latest.json, which the app's updater reads from
// https://github.com/<repo>/releases/latest/download/latest.json.
//
// Run by CI on main after every check has passed (see build.yml). Needs
// GH_TOKEN, GITHUB_REPOSITORY and the installer built with
// tauri.updater.conf.json (so its .sig is next to it).

import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const repo = process.env.GITHUB_REPOSITORY;
const { version } = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
const dir = 'target/release/bundle/nsis';
const installer = readdirSync(dir).find((f) => f.endsWith('-setup.exe') && f.includes(version));
if (!installer) throw new Error(`no ${version} installer in ${dir}`);
const signature = readFileSync(join(dir, `${installer}.sig`), 'utf8').trim();
const tag = `v${version}`;
const url = `https://github.com/${repo}/releases/download/${tag}/${installer}`;

// The commit's own words, first paragraph: what the window shows as "What's new".
const notes = (process.env.NOTES ?? '').split(/\n\s*\n/)[0].trim() || `Fujicloud ${version}`;

const latest = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  platforms: {
    'windows-x86_64': { signature, url },
    'windows-x86_64-nsis': { signature, url },
  },
};
writeFileSync('latest.json', JSON.stringify(latest, null, 2));
writeFileSync('notes.md', `${process.env.NOTES ?? notes}\n`);

execFileSync(
  'gh',
  ['release', 'create', tag, join(dir, installer), 'latest.json', '--repo', repo, '--title', `Fujicloud ${version}`, '--notes-file', 'notes.md', '--latest'],
  { stdio: 'inherit' },
);
console.log(`published ${tag}: ${url}`);
