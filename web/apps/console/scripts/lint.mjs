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
const htmlFiles = [path.join(rootDir, 'index.html')].filter((f) => fs.existsSync(f));
const testFiles = listFiles(path.join(rootDir, 'tests'), ['.ts', '.svelte']);
const importRegex = /(?:import|export)\s+(?:type\s+)?[\s\S]*?\s+from\s+['"]([^'"]+)['"]/g;
const sideEffectImportRegex = /import\s+['"]([^'"]+)['"]/g;
const bannedGrayRegex = /\b(slate|zinc|neutral)-(50|[1-9]00|950)\b/;
const allowedUiImports = new Set([
  '@gateway/ui',
  '@gateway/ui/tokens.css',
  '@gateway/ui/primitives',
  '@gateway/ui/layout',
  '@gateway/ui/agentic'
]);
const bannedUiKits = ['@mui/', 'antd', '@chakra-ui/', 'bits-ui', 'flowbite', 'daisyui', 'skeleton'];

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
  for (const file of [...srcFiles, ...htmlFiles, ...testFiles]) {
    const rel = path.relative(rootDir, file).replace(/\\/g, '/');
    const text = fs.readFileSync(file, 'utf8');

    for (const target of collectImports(text)) {
      if (target.startsWith('@gateway/ui')) {
        if (!allowedUiImports.has(target)) {
          console.error(`Boundary violation in ${rel}: disallowed @gateway/ui subpath '${target}'`);
          process.exit(1);
        }
      }
      if (
        target.includes('packages/ui') ||
        target.includes('src/internal') ||
        target.includes('.reference')
      ) {
        console.error(`Boundary violation in ${rel}: forbidden import '${target}'`);
        process.exit(1);
      }
      for (const kit of bannedUiKits) {
        if (target.startsWith(kit) || target === kit.replace(/\/$/, '')) {
          console.error(`Boundary violation in ${rel}: third-party UI kit '${target}' is prohibited`);
          process.exit(1);
        }
      }
    }

    const m = bannedGrayRegex.exec(text);
    if (m) {
      console.error(`Token purity violation in ${rel}: banned gray class '${m[0]}'`);
      process.exit(1);
    }
  }
}

if (mode === '--lint' || mode === '--all') {
  for (const file of srcFiles) {
    const rel = path.relative(rootDir, file).replace(/\\/g, '/');
    const text = fs.readFileSync(file, 'utf8');
    if (text.includes('console.log(')) {
      console.error(`Lint violation in ${rel}: remove console.log from console source`);
      process.exit(1);
    }
  }

  const appCssPath = path.join(rootDir, 'src', 'app.css');
  if (!fs.existsSync(appCssPath)) {
    console.error('Lint violation: missing src/app.css');
    process.exit(1);
  }
  const appCssText = fs.readFileSync(appCssPath, 'utf8');
  const sourceTargets = [...appCssText.matchAll(/@source\s+['"]([^'"]+)['"]\s*;/g)].map((m) => m[1]);
  const uiSourceTarget = sourceTargets.find((target) => {
    const resolved = path.resolve(path.dirname(appCssPath), target);
    if (fs.existsSync(resolved)) {
      return fs.existsSync(path.join(resolved, 'primitives', 'Switch.svelte'));
    }
    const parentPkg = path.join(path.dirname(resolved), 'package.json');
    if (fs.existsSync(parentPkg)) {
      const pkg = JSON.parse(fs.readFileSync(parentPkg, 'utf8'));
      return pkg.name === '@gateway/ui';
    }
    return false;
  });
  if (!uiSourceTarget) {
    console.error(
      'Lint violation in src/app.css: missing @source directive resolving to @gateway/ui component templates (needed so Tailwind v4 compiles @gateway/ui utility classes)'
    );
    process.exit(1);
  }

  const distAssetsDir = path.join(rootDir, 'dist', 'assets');
  if (fs.existsSync(distAssetsDir)) {
    const cssBundles = fs
      .readdirSync(distAssetsDir)
      .filter((name) => name.endsWith('.css'))
      .map((name) => fs.readFileSync(path.join(distAssetsDir, name), 'utf8'));
    if (cssBundles.length > 0) {
      const combinedCss = cssBundles.join('\n');
      const requiredClasses = ['.inline-flex', '.h-4', '.w-7', '.w-60', '.min-h-screen', '.fixed', '.inset-0'];
      const missing = requiredClasses.filter((cls) => !combinedCss.includes(cls));
      if (missing.length > 0) {
        console.error(
          `Lint violation in dist/assets/*.css: missing compiled @gateway/ui utility classes: ${missing.join(', ')}`
        );
        process.exit(1);
      }
    }
  }
}

console.log(`@gateway/console ${mode} check passed (${srcFiles.length} src, ${testFiles.length} test files).`);
