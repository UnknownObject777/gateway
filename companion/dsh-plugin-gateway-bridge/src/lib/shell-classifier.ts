const POSIX_MUTATING_COMMANDS = new Set([
  'rm',
  'mv',
  'cp',
  'mkdir',
  'rmdir',
  'touch',
  'chmod',
  'chown',
  'chgrp',
  'ln',
  'tee',
  'dd',
  'truncate',
  'install',
  'mktemp',
  'patch',
  'unzip',
  'shred',
  'unlink',
  'sponge',
]);

const PWSH_MUTATING_COMMANDS = new Set([
  'set-content',
  'sc',
  'out-file',
  'add-content',
  'ac',
  'remove-item',
  'rm',
  'del',
  'erase',
  'ri',
  'rd',
  'rmdir',
  'move-item',
  'mv',
  'move',
  'mi',
  'copy-item',
  'cp',
  'copy',
  'ci',
  'new-item',
  'ni',
  'md',
  'mkdir',
  'tee-object',
  'tee',
  'clear-content',
  'clc',
  'rename-item',
  'ren',
  'rni',
  'set-item',
  'si',
  'set-itemproperty',
  'sp',
  'remove-itemproperty',
  'rp',
  'new-itemproperty',
  'clear-item',
  'clear-itemproperty',
  'export-csv',
  'export-clixml',
  'out-gridview',
  'expand-archive',
  'compress-archive',
  'touch',
  'chmod',
  'chown',
  'ln',
  'dd',
  'truncate',
  'install',
]);

const GIT_MUTATING_SUBCOMMANDS = new Set([
  'add',
  'commit',
  'checkout',
  'switch',
  'restore',
  'reset',
  'clean',
  'rebase',
  'merge',
  'cherry-pick',
  'apply',
  'am',
  'push',
  'pull',
  'fetch',
  'rm',
  'mv',
  'revert',
  'init',
  'clone',
]);

const JS_PKG_MANAGERS = new Set(['npm', 'pnpm', 'yarn', 'bun']);
const JS_PKG_MUTATING_SUBCOMMANDS = new Set([
  'install',
  'i',
  'ci',
  'add',
  'remove',
  'rm',
  'uninstall',
  'update',
  'upgrade',
  'publish',
  'link',
]);

const SYSTEM_PKG_MANAGERS = new Set(['pip', 'pip3', 'apt', 'apt-get', 'brew', 'choco', 'winget', 'scoop']);
const CARGO_MUTATING_SUBCOMMANDS = new Set([
  'install',
  'uninstall',
  'add',
  'remove',
  'update',
  'publish',
  'clean',
  'fix',
]);

const NESTED_SHELL_PATTERN =
  /(?:^|[;&|({}\s])(?:(?:\/usr\/bin\/|\/bin\/)?(?:ba|z|da|k)?sh\s+-[a-z]*c\b|cmd(?:\.exe)?\s+\/[ck]\b|(?:pwsh|powershell)(?:\.exe)?\s+(?:-[a-z]*\s+)*(?:-(?:c|command|encodedcommand|enc|file|f)\b))/i;

const INTERPRETER_INLINE_PATTERN =
  /(?:^|[;&|({}\s])(?:python3?|py|node|deno|bun|ruby|perl|php|lua)\s+(?:-[a-z]*\s+)*-[ce]\b/i;

const DOTNET_FILE_WRITE_PATTERN =
  /\[(?:system\.)?io\.(?:file|directory|fileinfo|directoryinfo|streamwriter)\]::(?:write|append|create|delete|move|copy|open|replace)|new-object\s+(?:system\.)?io\.(?:streamwriter|fileinfo|filestream)\b/i;

type ShellKind = 'bash' | 'pwsh';

interface ScanSpanResult {
  endIndex: number;
  unclosed: boolean;
}

interface ShellLexResult {
  masked: string;
  substitutions: string[];
  hasUnclosed: boolean;
}

function scanSingleQuoted(command: string, start: number, shellKind: ShellKind): ScanSpanResult {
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

function scanBashBacktick(command: string, start: number, substitutions?: string[]): ScanSpanResult {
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

function scanDoubleQuoted(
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

function scanDollarParen(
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

function scanShellLexemes(command: string, shellKind: ShellKind): ShellLexResult {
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

function extractSubstitutions(command: string, shellKind: ShellKind): { substitutions: string[]; hasUnclosed: boolean } {
  const { substitutions, hasUnclosed } = scanShellLexemes(command, shellKind);
  return { substitutions, hasUnclosed };
}

function maskQuotedLiterals(command: string, shellKind: ShellKind): { masked: string; hasUnclosed: boolean } {
  const { masked, hasUnclosed } = scanShellLexemes(command, shellKind);
  return { masked, hasUnclosed };
}

function hasFileRedirection(unquoted: string): boolean {
  const withoutFdDuplication = unquoted.replace(/(?:^|(?<=[\s;|&({]))(?:\d+)?>&[012](?=$|[\s;|&)}])/g, ' ');
  return />/.test(withoutFdDuplication);
}

function splitSegments(unquoted: string, shellKind: ShellKind): string[] {
  const separator =
    shellKind === 'pwsh'
      ? /(?:&&|\|\||[;|\r\n(){}])+/
      : /(?:&&|\|\||[;|\r\n()]|(?:^|(?<=[\s;&|()]))\{(?=$|\s)|(?:^|(?<=[\s;&|()]))\}(?=$|[\s;&|()]))+/;
  return unquoted
    .split(separator)
    .map((segment) => segment.trim())
    .filter((segment) => segment.length > 0);
}

function extractCommandTokens(segment: string): string[] {
  const tokens = segment.split(/\s+/).filter((token) => token.length > 0);
  let idx = 0;

  while (idx < tokens.length) {
    const tok = tokens[idx];
    if (tok === '&' || tok === '@' || tok === 'command' || tok === 'env' || /^[A-Za-z_][A-Za-z0-9_]*=/.test(tok)) {
      idx += 1;
      continue;
    }
    break;
  }

  return tokens.slice(idx);
}

function isMutatingGitInvocation(tokens: readonly string[]): boolean {
  let idx = 1;
  while (idx < tokens.length) {
    const tok = tokens[idx].toLowerCase();
    if (tok === '-c' || tok === '--git-dir' || tok === '--work-tree') {
      idx += 2;
      continue;
    }
    if (tok.startsWith('-')) {
      idx += 1;
      continue;
    }
    if (GIT_MUTATING_SUBCOMMANDS.has(tok)) {
      return true;
    }
    if (tok === 'stash') {
      const next = tokens[idx + 1]?.toLowerCase();
      return next !== undefined && next !== 'list' && next !== 'show';
    }
    if (tok === 'worktree') {
      const next = tokens[idx + 1]?.toLowerCase();
      return next !== undefined && next !== 'list';
    }
    if (tok === 'branch' || tok === 'tag') {
      return tokens.slice(idx + 1).some((arg) => /^-(?:[dDmM]|-delete|-move|-copy)$/.test(arg));
    }
    return false;
  }
  return false;
}

function isMutatingSegment(toolName: ShellKind, segment: string): boolean {
  const tokens = extractCommandTokens(segment);
  if (tokens.length === 0) {
    return false;
  }

  if (toolName === 'bash' && tokens[0].includes('\\')) {
    return true;
  }
  if (toolName === 'pwsh' && tokens[0].includes('`')) {
    return true;
  }

  const head = tokens[0].toLowerCase().replace(/\.exe$/, '');
  const baseHead = head.includes('/') ? (head.split('/').pop() ?? head) : head;
  const normalizedHead = baseHead.includes('\\') ? (baseHead.split('\\').pop() ?? baseHead) : baseHead;

  if (
    normalizedHead.includes('__str__') ||
    normalizedHead.includes('__sub__') ||
    normalizedHead.includes('$') ||
    normalizedHead.includes('{') ||
    normalizedHead.includes('}') ||
    normalizedHead.includes('(') ||
    normalizedHead.includes(')')
  ) {
    return true;
  }

  if (toolName === 'bash' && POSIX_MUTATING_COMMANDS.has(normalizedHead)) {
    return true;
  }
  if (toolName === 'pwsh' && PWSH_MUTATING_COMMANDS.has(normalizedHead)) {
    return true;
  }

  if (normalizedHead === 'git') {
    return isMutatingGitInvocation(tokens);
  }
  if (JS_PKG_MANAGERS.has(normalizedHead)) {
    const sub = tokens[1]?.toLowerCase();
    return sub !== undefined && JS_PKG_MUTATING_SUBCOMMANDS.has(sub);
  }
  if (normalizedHead === 'cargo') {
    const sub = tokens[1]?.toLowerCase();
    return sub !== undefined && CARGO_MUTATING_SUBCOMMANDS.has(sub);
  }
  if (SYSTEM_PKG_MANAGERS.has(normalizedHead)) {
    const sub = tokens[1]?.toLowerCase();
    return sub !== undefined && JS_PKG_MUTATING_SUBCOMMANDS.has(sub);
  }

  if (normalizedHead === 'sed' && tokens.some((arg) => /^-[a-z]*i/.test(arg) || arg === '--in-place')) {
    return true;
  }
  if (normalizedHead === 'perl' && tokens.some((arg) => /^-[a-z]*[ie]/.test(arg))) {
    return true;
  }
  if (normalizedHead === 'find' && tokens.some((arg) => arg === '-delete' || arg === '-exec' || arg === '-execdir')) {
    return true;
  }
  if (
    normalizedHead === 'tar' &&
    tokens.some((arg) => /^-[a-z]*[xc]/.test(arg) || arg === '--extract' || arg === '--create')
  ) {
    return true;
  }
  if (
    (normalizedHead === 'curl' || normalizedHead === 'invoke-webrequest' || normalizedHead === 'iwr') &&
    tokens.some((arg) => /^(-o|-O|--output|-outfile)$/i.test(arg))
  ) {
    return true;
  }
  if (
    normalizedHead === 'wget' &&
    tokens.some((arg, index) => (/^(-O|--output-document|-outfile)$/i.test(arg) && tokens[index + 1] !== '-'))
  ) {
    return true;
  }

  return false;
}

export function isMutatingShellCommand(toolName: ShellKind, command?: string, depth = 0): boolean {
  if (depth > 4) {
    return true;
  }
  const trimmed = command?.trim() ?? '';
  if (!trimmed) {
    return true;
  }

  if (
    NESTED_SHELL_PATTERN.test(trimmed) ||
    INTERPRETER_INLINE_PATTERN.test(trimmed) ||
    DOTNET_FILE_WRITE_PATTERN.test(trimmed)
  ) {
    return true;
  }

  const extracted = extractSubstitutions(trimmed, toolName);
  if (extracted.hasUnclosed) {
    return true;
  }
  for (const nested of extracted.substitutions) {
    if (isMutatingShellCommand(toolName, nested, depth + 1)) {
      return true;
    }
  }

  const { masked: unquoted, hasUnclosed } = maskQuotedLiterals(trimmed, toolName);
  if (hasUnclosed || hasFileRedirection(unquoted)) {
    return true;
  }

  for (const segment of splitSegments(unquoted, toolName)) {
    if (isMutatingSegment(toolName, segment)) {
      return true;
    }
  }

  return false;
}
