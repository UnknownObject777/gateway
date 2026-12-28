export type ShellKind = 'bash' | 'pwsh';

export interface ScanSpanResult {
  endIndex: number;
  unclosed: boolean;
}

export interface ShellLexResult {
  masked: string;
  substitutions: string[];
  hasUnclosed: boolean;
}

export function scanSingleQuoted(command: string, start: number, shellKind: ShellKind): ScanSpanResult {
  let i = start + 1;
  while (i < command.length) {
    if (command[i] === "'") {
      if (shellKind === 'pwsh' && command[i + 1] === "'") {
        i += 2;
        continue;
      }
      return { endIndex: i + 1, unclosed: false };
    }
    i += 1;
  }
  return { endIndex: command.length, unclosed: true };
}

export function scanAnsiCSingleQuoted(command: string, start: number): ScanSpanResult {
  let i = start + 2;
  while (i < command.length) {
    const ch = command[i];
    if (ch === '\\') {
      if (i + 1 >= command.length) {
        return { endIndex: command.length, unclosed: true };
      }
      i += 2;
      continue;
    }
    if (ch === "'") {
      return { endIndex: i + 1, unclosed: false };
    }
    i += 1;
  }
  return { endIndex: command.length, unclosed: true };
}

export function scanBashBacktick(command: string, start: number, substitutions?: string[]): ScanSpanResult {
  let i = start + 1;
  while (i < command.length) {
    const ch = command[i];
    if (ch === '\\') {
      if (i + 1 >= command.length) {
        return { endIndex: command.length, unclosed: true };
      }
      i += 2;
      continue;
    }
    if (ch === '`') {
      substitutions?.push(command.slice(start + 1, i));
      return { endIndex: i + 1, unclosed: false };
    }
    if (ch === '$' && command[i + 1] === "'") {
      const ansi = scanAnsiCSingleQuoted(command, i);
      if (ansi.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = ansi.endIndex;
      continue;
    }
    if (ch === "'") {
      const sq = scanSingleQuoted(command, i, 'bash');
      if (sq.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = sq.endIndex;
      continue;
    }
    if (ch === '"') {
      const dq = scanDoubleQuoted(command, i, 'bash');
      if (dq.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = dq.endIndex;
      continue;
    }
    i += 1;
  }
  return { endIndex: command.length, unclosed: true };
}

export function scanDoubleQuoted(
  command: string,
  start: number,
  shellKind: ShellKind,
  substitutions?: string[],
): ScanSpanResult {
  let i = start + 1;
  while (i < command.length) {
    const ch = command[i];
    if (shellKind === 'bash' && ch === '\\') {
      if (i + 1 >= command.length) {
        return { endIndex: command.length, unclosed: true };
      }
      i += 2;
      continue;
    }
    if (shellKind === 'pwsh' && ch === '`') {
      if (i + 1 >= command.length) {
        return { endIndex: command.length, unclosed: true };
      }
      i += 2;
      continue;
    }
    if (ch === '"') {
      if (shellKind === 'pwsh' && command[i + 1] === '"') {
        i += 2;
        continue;
      }
      return { endIndex: i + 1, unclosed: false };
    }
    if (ch === '$' && command[i + 1] === '(') {
      const sub = scanDollarParen(command, i, shellKind, substitutions);
      if (sub.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = sub.endIndex;
      continue;
    }
    if (shellKind === 'bash' && ch === '`') {
      const bt = scanBashBacktick(command, i, substitutions);
      if (bt.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = bt.endIndex;
      continue;
    }
    i += 1;
  }
  return { endIndex: command.length, unclosed: true };
}

export function scanDollarParen(
  command: string,
  start: number,
  shellKind: ShellKind,
  substitutions?: string[],
): ScanSpanResult {
  let i = start + 2;
  let depth = 1;
  while (i < command.length && depth > 0) {
    const ch = command[i];
    if ((shellKind === 'bash' && ch === '\\') || (shellKind === 'pwsh' && ch === '`')) {
      if (i + 1 >= command.length) {
        return { endIndex: command.length, unclosed: true };
      }
      i += 2;
      continue;
    }
    if (shellKind === 'bash' && ch === '$' && command[i + 1] === "'") {
      const ansi = scanAnsiCSingleQuoted(command, i);
      if (ansi.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = ansi.endIndex;
      continue;
    }
    if (ch === "'") {
      const sq = scanSingleQuoted(command, i, shellKind);
      if (sq.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = sq.endIndex;
      continue;
    }
    if (ch === '"') {
      const dq = scanDoubleQuoted(command, i, shellKind);
      if (dq.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = dq.endIndex;
      continue;
    }
    if (shellKind === 'bash' && ch === '`') {
      const bt = scanBashBacktick(command, i);
      if (bt.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = bt.endIndex;
      continue;
    }
    if (ch === '(') {
      depth += 1;
      i += 1;
      continue;
    }
    if (ch === ')') {
      depth -= 1;
      if (depth === 0) {
        substitutions?.push(command.slice(start + 2, i));
        return { endIndex: i + 1, unclosed: false };
      }
      i += 1;
      continue;
    }
    i += 1;
  }
  return { endIndex: command.length, unclosed: true };
}

export function scanShellLexemes(command: string, shellKind: ShellKind): ShellLexResult {
  const substitutions: string[] = [];
  let masked = '';
  let i = 0;

  while (i < command.length) {
    const ch = command[i];
    if ((shellKind === 'bash' && ch === '\\') || (shellKind === 'pwsh' && ch === '`')) {
      if (i + 1 >= command.length) {
        return { masked, substitutions, hasUnclosed: true };
      }
      masked += ch + command[i + 1];
      i += 2;
      continue;
    }
    if (shellKind === 'bash' && ch === '$' && command[i + 1] === "'") {
      const ansi = scanAnsiCSingleQuoted(command, i);
      if (ansi.unclosed) {
        return { masked, substitutions, hasUnclosed: true };
      }
      masked += '__STR__';
      i = ansi.endIndex;
      continue;
    }
    if (ch === "'") {
      const sq = scanSingleQuoted(command, i, shellKind);
      if (sq.unclosed) {
        return { masked, substitutions, hasUnclosed: true };
      }
      masked += '__STR__';
      i = sq.endIndex;
      continue;
    }
    if (ch === '"') {
      const dq = scanDoubleQuoted(command, i, shellKind, substitutions);
      if (dq.unclosed) {
        return { masked, substitutions, hasUnclosed: true };
      }
      masked += '__STR__';
      i = dq.endIndex;
      continue;
    }
    if (ch === '$' && command[i + 1] === '(') {
      const sub = scanDollarParen(command, i, shellKind, substitutions);
      if (sub.unclosed) {
        return { masked, substitutions, hasUnclosed: true };
      }
      masked += '__SUB__';
      i = sub.endIndex;
      continue;
    }
    if (shellKind === 'bash' && ch === '`') {
      const bt = scanBashBacktick(command, i, substitutions);
      if (bt.unclosed) {
        return { masked, substitutions, hasUnclosed: true };
      }
      masked += '__SUB__';
      i = bt.endIndex;
      continue;
    }
    masked += ch;
    i += 1;
  }

  return { masked, substitutions, hasUnclosed: false };
}

export function hasFileRedirection(unquoted: string): boolean {
  const withoutFdDuplication = unquoted.replace(/(?:^|(?<=[\s;|&({]))(?:\d+)?>&[012](?=$|[\s;|&)}])/g, ' ');
  return />/.test(withoutFdDuplication);
}

export function splitSegments(unquoted: string, shellKind: ShellKind): string[] {
  const separator =
    shellKind === 'pwsh'
      ? /(?:&&|\|\||(?<![>&<])&(?![>&])|[;|\r\n(){}])+/
      : /(?:&&|\|\||(?<![>&<])&(?![>&])|[;|\r\n()]|(?:^|(?<=[\s;&|()]))\{(?=$|\s)|(?:^|(?<=[\s;&|()]))\}(?=$|[\s;&|()]))+/;
  return unquoted
    .split(separator)
    .map((segment) => segment.trim())
    .filter((segment) => segment.length > 0);
}

export function extractCommandTokens(segment: string): string[] {
  const tokens = segment.split(/\s+/).filter((token) => token.length > 0);
  let idx = 0;

  while (idx < tokens.length) {
    const tok = tokens[idx];
    if (tok === '@' || tok === 'command' || tok === 'env' || /^[A-Za-z_][A-Za-z0-9_]*=/.test(tok)) {
      idx += 1;
      continue;
    }
    break;
  }

  return tokens.slice(idx);
}
