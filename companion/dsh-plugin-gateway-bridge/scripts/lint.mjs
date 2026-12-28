import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const mode = process.argv[2] ?? '--all';

function listTsFiles(dir) {
  if (!fs.existsSync(dir)) return [];
  const results = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...listTsFiles(full));
    } else if (entry.isFile() && entry.name.endsWith('.ts')) {
      results.push(full);
    }
  }
  return results;
}

const srcFiles = listTsFiles(path.join(rootDir, 'src'));
const testFiles = listTsFiles(path.join(rootDir, 'tests'));
const importRegex = /(?:import|export)\s+[^'"]*?from\s+['"]([^'"]+)['"]/g;

if (mode === '--boundaries' || mode === '--all') {
  for (const file of srcFiles) {
    const text = fs.readFileSync(file, 'utf8');
    for (const match of text.matchAll(importRegex)) {
      const target = match[1];
      if (target.includes('.reference') || target.includes('/tests/') || target.startsWith('../tests')) {
        console.error(`Boundary violation in ${path.relative(rootDir, file)}: forbidden import '${target}'`);
        process.exit(1);
      }
    }
  }
  for (const file of testFiles) {
    const text = fs.readFileSync(file, 'utf8');
    for (const match of text.matchAll(importRegex)) {
      const target = match[1];
      if (target.includes('/src/lib/') || target.includes('../src/lib')) {
        console.error(`Boundary violation in ${path.relative(rootDir, file)}: tests must import public entry '../src/index.js', not '${target}'`);
        process.exit(1);
      }
    }
  }
}

if (mode === '--lint' || mode === '--all') {
  for (const file of [...srcFiles, ...testFiles]) {
    const text = fs.readFileSync(file, 'utf8');
    if (text.includes('console.log(')) {
      console.error(`Lint violation in ${path.relative(rootDir, file)}: avoid console.log in bridge source/tests`);
      process.exit(1);
    }
  }
}
