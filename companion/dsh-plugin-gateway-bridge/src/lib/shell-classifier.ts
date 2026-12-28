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
  /(?:^|[;&|(\s])(?:(?:\/usr\/bin\/|\/bin\/)?(?:ba|z|da|k)?sh\s+-[a-z]*c\b|cmd(?:\.exe)?\s+\/[ck]\b|(?:pwsh|powershell)(?:\.exe)?\s+(?:-[a-z]*\s+)*(?:-(?:c|command|encodedcommand|enc|file|f)\b))/i;

const INTERPRETER_INLINE_PATTERN =
  /(?:^|[;&|(\s])(?:python3?|py|node|deno|bun|ruby|perl|php|lua)\s+(?:-[a-z]*\s+)*-[ce]\b/i;

const DOTNET_FILE_WRITE_PATTERN =
  /\[(?:system\.)?io\.(?:file|directory|fileinfo|directoryinfo|streamwriter)\]::(?:write|append|create|delete|move|copy|open|replace)|new-object\s+(?:system\.)?io\.(?:streamwriter|fileinfo|filestream)\b/i;

function extractSubstitutions(command: string): string[] {
  const extracted: string[] = [];
  let inSingle = false;
  let i = 0;

  while (i < command.length) {
    const ch = command[i];
    if (ch === '\\' && !inSingle) {
      i += 2;
      continue;
    }
    if (ch === "'") {
      inSingle = !inSingle;
      i += 1;
      continue;
    }
    if (!inSingle && ch === '$' && command[i + 1] === '(') {
      let depth = 1;
      let j = i + 2;
      let innerSingle = false;
      let innerDouble = false;
      while (j < command.length && depth > 0) {
        const inner = command[j];
        if (inner === '\\' && !innerSingle) {
          j += 2;
          continue;
        }
        if (inner === "'" && !innerDouble) {
          innerSingle = !innerSingle;
        } else if (inner === '"' && !innerSingle) {
          innerDouble = !innerDouble;
        } else if (!innerSingle && !innerDouble) {
          if (inner === '(') depth += 1;
          else if (inner === ')') depth -= 1;
        }
        j += 1;
      }
      extracted.push(command.slice(i + 2, depth === 0 ? j - 1 : j));
      i = j;
      continue;
    }
    if (!inSingle && ch === '`') {
      let j = i + 1;
      while (j < command.length && command[j] !== '`') {
        if (command[j] === '\\') j += 2;
        else j += 1;
      }
      extracted.push(command.slice(i + 1, j));
      i = j + 1;
      continue;
    }
    i += 1;
  }

  return extracted;
}

function maskQuotedLiterals(command: string): string {
  let result = '';
  let i = 0;

  while (i < command.length) {
    const ch = command[i];
    if (ch === '\\') {
      result += ch + (command[i + 1] ?? '');
      i += 2;
      continue;
    }
    if (ch === "'") {
      i += 1;
      while (i < command.length && command[i] !== "'") {
        i += 1;
      }
      i += 1;
      result += '__STR__';
      continue;
    }
    if (ch === '"') {
      i += 1;
      while (i < command.length && command[i] !== '"') {
        if (command[i] === '\\' || command[i] === '`') {
          i += 2;
        } else {
          i += 1;
        }
      }
      i += 1;
      result += '__STR__';
      continue;
    }
    result += ch;
    i += 1;
  }

  return result;
}

function hasFileRedirection(unquoted: string): boolean {
  const withoutFdDuplication = unquoted.replace(/(?:^|(?<=[\s;|&(]))(?:\d+)?>&[012](?=$|[\s;|&)])/g, ' ');
  return />/.test(withoutFdDuplication);
}

function splitSegments(unquoted: string): string[] {
  return unquoted
    .split(/(?:&&|\|\||[;|\r\n])+/)
    .map((segment) => segment.trim())
    .filter((segment) => segment.length > 0);
}

function extractCommandTokens(segment: string): string[] {
  const tokens = segment.split(/\s+/).filter((token) => token.length > 0);
  let idx = 0;

  while (idx < tokens.length) {
    const tok = tokens[idx];
    if (tok === '&' || tok === 'command' || tok === 'env' || /^[A-Za-z_][A-Za-z0-9_]*=/.test(tok)) {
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

function isMutatingSegment(toolName: 'bash' | 'pwsh', segment: string): boolean {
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

  if (normalizedHead === '__str__' || normalizedHead.includes('__str__')) {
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

export function isMutatingShellCommand(toolName: 'bash' | 'pwsh', command?: string, depth = 0): boolean {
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

  for (const nested of extractSubstitutions(trimmed)) {
    if (isMutatingShellCommand(toolName, nested, depth + 1)) {
      return true;
    }
  }

  const unquoted = maskQuotedLiterals(trimmed);
  if (hasFileRedirection(unquoted)) {
    return true;
  }

  for (const segment of splitSegments(unquoted)) {
    if (isMutatingSegment(toolName, segment)) {
      return true;
    }
  }

  return false;
}
