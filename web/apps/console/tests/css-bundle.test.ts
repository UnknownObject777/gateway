// @vitest-environment node
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'vite';
import { describe, expect, it } from 'vitest';

const consoleRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

describe('@gateway/console Tailwind v4 CSS bundle', () => {
  it('compiles @gateway/ui component utility classes into the production CSS asset', async () => {
    const result = await build({
      root: consoleRoot,
      configFile: path.join(consoleRoot, 'vite.config.ts'),
      logLevel: 'silent',
      build: {
        write: false
      }
    });

    const outputs = Array.isArray(result) ? result : [result];
    const cssText = outputs
      .flatMap((entry) => ('output' in entry ? entry.output : []))
      .flatMap((chunk) => {
        if (chunk.type !== 'asset' || !chunk.fileName.endsWith('.css')) {
          return [];
        }
        return [
          typeof chunk.source === 'string'
            ? chunk.source
            : Buffer.from(chunk.source).toString('utf8')
        ];
      })
      .join('\n');

    expect(cssText.length).toBeGreaterThan(0);
    for (const selector of [
      '.inline-flex',
      '.h-4',
      '.w-7',
      '.w-60',
      '.min-h-screen',
      '.grid-cols-1',
      '.fixed',
      '.inset-0'
    ]) {
      expect(cssText).toContain(selector);
    }
  });
});
