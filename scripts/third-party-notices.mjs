#!/usr/bin/env node
// The third-party packages the app is built from, with their licences.
//
//   npm run licenses         writes THIRD-PARTY-NOTICES.md
//   npm run licenses:check   fails when a package's licence is not one OpenPrompt
//                            can ship under Apache-2.0, or the file is out of date
//
// Rust crates come from `cargo metadata` (every platform's, so the list is the
// same wherever it is made); npm packages from package-lock.json, the ones not
// marked dev. Run it after adding or updating a dependency, and commit the file.

import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const out = join(root, 'THIRD-PARTY-NOTICES.md');

/** Licences that can be shipped in an Apache-2.0 app without changing its terms. */
const ALLOWED = new Set([
  '0BSD',
  'Apache-2.0',
  'Apache-2.0 WITH LLVM-exception',
  'BlueOak-1.0.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'BSL-1.0',
  'CC-BY-4.0',
  'CC0-1.0',
  'CDLA-Permissive-2.0',
  'ISC',
  'MIT',
  'MIT-0',
  // file-level copyleft: fine unmodified, and its source is the upstream package
  'MPL-2.0',
  'Unicode-3.0',
  'Unlicense',
  'Zlib',
]);

/**
 * Packages whose manifest names no licence, read from the licence files in
 * their repository. Say where each was read.
 */
const KNOWN = {
  // LICENSE_MIT and LICENSE_APACHE-2.0 at github.com/ahkohd/tauri-nspanel (branch v2)
  'tauri-nspanel': 'MIT OR Apache-2.0',
};

/** Whether one of the expression's alternatives is made of allowed licences only. */
function allowed(expression) {
  const text = expression.replace(/[()]/g, ' ').replace(/\s*\/\s*/g, ' OR ');
  return text
    .split(/\s+OR\s+/i)
    .some(option => option.split(/\s+AND\s+/i).every(id => ALLOWED.has(id.trim())));
}

function crates() {
  const meta = JSON.parse(
    execFileSync(
      'cargo',
      ['metadata', '--format-version', '1', '--locked', '--manifest-path', 'src-tauri/Cargo.toml'],
      { cwd: root, encoding: 'utf8', maxBuffer: 256 * 1024 * 1024 }
    )
  );
  const own = new Set(meta.workspace_members);
  return meta.packages
    .filter(p => !own.has(p.id))
    .map(p => ({
      name: p.name,
      version: p.version,
      license: p.license ?? KNOWN[p.name] ?? '',
      url: p.repository ?? p.homepage ?? `https://crates.io/crates/${p.name}`,
    }));
}

function npmPackages() {
  const lock = JSON.parse(readFileSync(join(root, 'package-lock.json'), 'utf8'));
  return Object.entries(lock.packages)
    .filter(([path, p]) => path && !p.dev)
    .map(([path, p]) => {
      const name = path.slice(path.lastIndexOf('node_modules/') + 'node_modules/'.length);
      const license = typeof p.license === 'string' ? p.license : '';
      return {
        name,
        version: p.version,
        license: license || KNOWN[name] || '',
        url: `https://www.npmjs.com/package/${name}`,
      };
    });
}

const byName = (a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version);
const table = list =>
  [
    '| Package | Version | Licence |',
    '| --- | --- | --- |',
    ...list
      .sort(byName)
      .map(p => `| [${p.name}](${p.url}) | ${p.version} | ${p.license || 'unknown'} |`),
  ].join('\n');

const rust = crates();
const npm = npmPackages();
const text = `# Third-party notices

OpenPrompt is licensed under the Apache License 2.0 ([LICENSE](LICENSE)). It is
built from the packages below, each under its own licence. Where a package
offers a choice of licences, OpenPrompt takes it under one that is compatible
with Apache-2.0.

This file is generated: \`npm run licenses\`. Do not edit it by hand.

The full text of each licence is in the package itself, at the link in the
first column.

## Rust crates (${rust.length})

Every crate in \`src-tauri/Cargo.lock\`, on every platform. A build for one
platform contains only that platform's.

${table(rust)}

## npm packages (${npm.length})

The packages the interface is built from (\`package-lock.json\`, without the
development-only ones).

${table(npm)}
`;

const refused = [...rust, ...npm].filter(p => !p.license || !allowed(p.license));
for (const p of refused) {
  console.error(`not allowed: ${p.name} ${p.version}: ${p.license || 'no licence named'}`);
}

if (process.argv.includes('--check')) {
  let current = '';
  try {
    current = readFileSync(out, 'utf8');
  } catch {
    // no file yet: out of date
  }
  if (current !== text) {
    console.error('THIRD-PARTY-NOTICES.md is out of date. Run: npm run licenses');
    process.exit(1);
  }
  if (refused.length) process.exit(1);
  console.log(`licences: ok (${rust.length} crates, ${npm.length} npm packages)`);
} else {
  writeFileSync(out, text);
  console.log(`wrote THIRD-PARTY-NOTICES.md (${rust.length} crates, ${npm.length} npm packages)`);
  if (refused.length) process.exit(1);
}
