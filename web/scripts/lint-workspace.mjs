import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const bannedGrayRe = /\b(slate|zinc|neutral)-(50|[1-9]00|950)\b/;
const excludedDirs = new Set(['node_modules', 'dist', 'build', '.svelte-kit']);
const codeExts = new Set(['.ts', '.tsx', '.js', '.jsx', '.svelte', '.css', '.html']);

function walk(dir) {
  if (!fs.existsSync(dir)) return [];
  const results = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!excludedDirs.has(entry.name)) {
        results.push(...walk(full));
      }
    } else if (entry.isFile()) {
      results.push(full);
    }
  }
  return results;
}

const files = walk(webRoot).filter((f) => codeExts.has(path.extname(f).toLowerCase()));
const errors = [];

for (const file of files) {
  const rel = path.relative(webRoot, file).replace(/\\/g, '/');
  const content = fs.readFileSync(file, 'utf8');
  if (path.basename(file) !== 'tokens.css') {
    const lines = content.split(/\r?\n/);
    for (let i = 0; i < lines.length; i++) {
      const m = bannedGrayRe.exec(lines[i]);
      if (m) {
        errors.push(`${rel}:${i + 1}: banned gray class '${m[0]}'`);
      }
    }
  }
  if (content.includes('.reference/open-webui') || content.includes('.reference\\open-webui')) {
    errors.push(`${rel}: forbidden reference to .reference/open-webui`);
  }
}

if (errors.length > 0) {
  for (const err of errors) {
    console.error(`Boundary/Purity error: ${err}`);
  }
  process.exit(1);
}

console.log(`Web workspace boundary & purity check passed (${files.length} files scanned).`);
