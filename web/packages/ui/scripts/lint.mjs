import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const mode = process.argv[2] ?? '--all';

function listFiles(dir, exts) {
  if (!fs.existsSync(dir)) return [];
  const results = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...listFiles(full, exts));
    } else if (entry.isFile() && exts.some((ext) => entry.name.endsWith(ext))) {
      results.push(full);
    }
  }
  return results;
}

const srcFiles = listFiles(path.join(rootDir, 'src'), ['.ts', '.svelte', '.css']);
const testFiles = listFiles(path.join(rootDir, 'tests'), ['.ts', '.svelte']);
const importRegex = /(?:import|export)\s+(?:type\s+)?[\s\S]*?\s+from\s+['"]([^'"]+)['"]/g;
const sideEffectImportRegex = /import\s+['"]([^'"]+)['"]/g;
const bannedGrayRegex = /\b(slate|zinc|neutral)-(50|[1-9]00|950)\b/;
const networkCallRegex = /\b(fetch\s*\(|new\s+XMLHttpRequest|new\s+WebSocket|new\s+EventSource)\b/;

function collectImports(content) {
  const targets = [];
  for (const m of content.matchAll(importRegex)) {
    targets.push(m[1]);
  }
  for (const m of content.matchAll(sideEffectImportRegex)) {
    targets.push(m[1]);
  }
  return targets;
}

if (mode === '--boundaries' || mode === '--all') {
  const pkg = JSON.parse(fs.readFileSync(path.join(rootDir, 'package.json'), 'utf8'));
  const exportKeys = Object.keys(pkg.exports ?? {});
  for (const required of ['.', './tokens.css', './primitives', './layout', './agentic']) {
    if (!exportKeys.includes(required)) {
      console.error(`Boundary violation in package.json: missing required export '${required}'`);
      process.exit(1);
    }
  }
  for (const key of exportKeys) {
    if (key.includes('internal')) {
      console.error(`Boundary violation in package.json: internal path '${key}' must not be exported`);
      process.exit(1);
    }
  }

  for (const file of srcFiles) {
    const rel = path.relative(rootDir, file).replace(/\\/g, '/');
    const text = fs.readFileSync(file, 'utf8');

    for (const target of collectImports(text)) {
      if (
        target.includes('apps/') ||
        target.includes('@gateway/console') ||
        target.includes('.reference') ||
        target.includes('/tests/') ||
        target.startsWith('../tests')
      ) {
        console.error(`Boundary violation in ${rel}: forbidden import '${target}'`);
        process.exit(1);
      }
      const isRelative = target.startsWith('.') || target.startsWith('/');
      const isAllowedExternal =
        target === 'svelte' ||
        target.startsWith('svelte/') ||
        target === 'tailwindcss';
      if (!isRelative && !isAllowedExternal) {
        console.error(`Boundary violation in ${rel}: unexpected external dependency '${target}' in @gateway/ui`);
        process.exit(1);
      }
    }

    if (networkCallRegex.test(text)) {
      console.error(`Boundary violation in ${rel}: @gateway/ui must not perform network calls`);
      process.exit(1);
    }

    if (path.basename(file) !== 'tokens.css') {
      const m = bannedGrayRegex.exec(text);
      if (m) {
        console.error(`Token purity violation in ${rel}: banned gray class '${m[0]}'`);
        process.exit(1);
      }
    }
  }

  for (const file of testFiles) {
    const rel = path.relative(rootDir, file).replace(/\\/g, '/');
    const text = fs.readFileSync(file, 'utf8');
    for (const target of collectImports(text)) {
      if (target.includes('/internal/') || target.endsWith('/internal')) {
        console.error(`Boundary violation in ${rel}: tests must use public exports, not '${target}'`);
        process.exit(1);
      }
    }
  }
}

if (mode === '--lint' || mode === '--all') {
  for (const file of srcFiles) {
    const rel = path.relative(rootDir, file).replace(/\\/g, '/');
    const text = fs.readFileSync(file, 'utf8');
    if (text.includes('console.log(')) {
      console.error(`Lint violation in ${rel}: remove console.log from @gateway/ui source`);
      process.exit(1);
    }
  }
}

console.log(`@gateway/ui ${mode} check passed (${srcFiles.length} src, ${testFiles.length} test files).`);
