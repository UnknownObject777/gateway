const PLACEHOLDER_REGEX = /\{([a-zA-Z0-9_]+)\}/g;

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function extractPlaceholders(template: string): string[] {
  const tokens: string[] = [];
  for (const match of template.matchAll(PLACEHOLDER_REGEX)) {
    const token = match[1];
    if (token !== undefined) {
      tokens.push(token);
    }
  }
  tokens.sort();
  return tokens;
}

function compareNodes(
  enNode: unknown,
  zhNode: unknown,
  keyPath: string,
  errors: string[]
): void {
  const enIsRecord = isPlainRecord(enNode);
  const zhIsRecord = isPlainRecord(zhNode);

  if (enIsRecord && zhIsRecord) {
    const enKeys = Object.keys(enNode).sort();
    const zhKeys = Object.keys(zhNode).sort();
    const enKeySet = new Set(enKeys);
    const zhKeySet = new Set(zhKeys);

    for (const key of enKeys) {
      const childPath = keyPath ? `${keyPath}.${key}` : key;
      if (!zhKeySet.has(key)) {
        errors.push(`Missing key in zh-CN catalog: "${childPath}"`);
        continue;
      }
      compareNodes(enNode[key], zhNode[key], childPath, errors);
    }

    for (const key of zhKeys) {
      if (!enKeySet.has(key)) {
        const childPath = keyPath ? `${keyPath}.${key}` : key;
        errors.push(`Extra key in zh-CN catalog: "${childPath}"`);
      }
    }
    return;
  }

  if (enIsRecord !== zhIsRecord) {
    errors.push(
      `Structure mismatch at "${keyPath || '<root>'}": expected ${
        enIsRecord ? 'object' : typeof enNode
      } in zh-CN catalog, got ${zhIsRecord ? 'object' : typeof zhNode}`
    );
    return;
  }

  if (typeof enNode !== 'string' || enNode.trim().length === 0) {
    errors.push(`Invalid or empty leaf string in en catalog at "${keyPath}"`);
  }
  if (typeof zhNode !== 'string' || zhNode.trim().length === 0) {
    errors.push(`Invalid or empty leaf string in zh-CN catalog at "${keyPath}"`);
  }

  if (typeof enNode === 'string' && typeof zhNode === 'string') {
    const enPlaceholders = extractPlaceholders(enNode);
    const zhPlaceholders = extractPlaceholders(zhNode);
    if (
      enPlaceholders.length !== zhPlaceholders.length ||
      enPlaceholders.some((token, idx) => token !== zhPlaceholders[idx])
    ) {
      errors.push(
        `Placeholder mismatch at "${keyPath}": en=[${enPlaceholders.join(', ')}], zh-CN=[${zhPlaceholders.join(', ')}]`
      );
    }
  }
}

export function validateCatalogParity(
  enCatalog: Record<string, unknown>,
  zhCatalog: Record<string, unknown>
): string[] {
  const errors: string[] = [];
  if (!isPlainRecord(enCatalog)) {
    errors.push('en catalog root must be a plain object');
    return errors;
  }
  if (!isPlainRecord(zhCatalog)) {
    errors.push('zh-CN catalog root must be a plain object');
    return errors;
  }
  compareNodes(enCatalog, zhCatalog, '', errors);
  return errors;
}
