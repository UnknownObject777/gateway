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

const DOTNET_FILE_WRITE_PATTERN =
  /\[(?:system\.)?io\.(?:file|directory|fileinfo|directoryinfo|streamwriter)\]::(?:write|append|create|delete|move|copy|open|replace)|new-object\s+(?:system\.)?io\.(?:streamwriter|fileinfo|filestream)\b/i;

const NESTED_SHELL_HEADS = new Set(['sh', 'bash', 'zsh', 'dash', 'ksh', 'cmd', 'pwsh', 'powershell']);

const INTERPRETER_HEADS = new Set(['python', 'python3', 'py', 'node', 'deno', 'bun', 'ruby', 'perl', 'php', 'lua']);

const SAFE_INSPECTION_FLAGS = new Set(['--version', '-v', '-V', '--help', '-h', '-?']);

const FIND_MUTATING_FLAGS = new Set([
  '-delete',
  '-exec',
  '-execdir',
  '-ok',
  '-okdir',
  '-fls',
  '-fprint',
  '-fprint0',
  '-fprintf',
]);

const FIND_QUOTED_ARG_PREDECESSORS = new Set([
  '-name',
  '-iname',
  '-path',
  '-ipath',
  '-wholename',
  '-iwholename',
  '-regex',
  '-iregex',
]);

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

function scanAnsiCSingleQuoted(command: string, start: number): ScanSpanResult {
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

function hasFileRedirection(unquoted: string): boolean {
  const withoutFdDuplication = unquoted.replace(/(?:^|(?<=[\s;|&({]))(?:\d+)?>&[012](?=$|[\s;|&)}])/g, ' ');
  return />/.test(withoutFdDuplication);
}

function splitSegments(unquoted: string, shellKind: ShellKind): string[] {
  const separator =
    shellKind === 'pwsh'
      ? /(?:&&|\|\||(?<![>&<])&(?![>&])|[;|\r\n(){}])+/
      : /(?:&&|\|\||(?<![>&<])&(?![>&])|[;|\r\n()]|(?:^|(?<=[\s;&|()]))\{(?=$|\s)|(?:^|(?<=[\s;&|()]))\}(?=$|[\s;&|()]))+/;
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
    if (tok === '@' || tok === 'command' || tok === 'env' || /^[A-Za-z_][A-Za-z0-9_]*=/.test(tok)) {
      idx += 1;
      continue;
    }
    break;
  }

  return tokens.slice(idx);
}

function isObfuscatedToken(
  token: string,
  toolName: ShellKind,
  options: { allowStrMask?: boolean } = {},
): boolean {
  const lower = token.toLowerCase();
  if (!options.allowStrMask && lower.includes('__str__')) {
    return true;
  }
  return (
    lower.includes('__sub__') ||
    lower.includes('$') ||
    (toolName === 'bash' && lower.includes('\\')) ||
    (toolName === 'pwsh' && lower.includes('`'))
  );
}

function isMutatingGitInvocation(tokens: readonly string[], toolName: ShellKind): boolean {
  let idx = 1;
  while (idx < tokens.length) {
    const rawTok = tokens[idx];
    if (isObfuscatedToken(rawTok, toolName)) {
      return true;
    }
    if (rawTok === '-C') {
      if (idx + 1 >= tokens.length) {
        return true;
      }
      idx += 2;
      continue;
    }
    if (rawTok.startsWith('-c')) {
      return true;
    }
    const tok = rawTok.toLowerCase();
    if (
      tok === '--exec-path' ||
      tok.startsWith('--exec-path=') ||
      tok === '--config-env' ||
      tok.startsWith('--config-env=')
    ) {
      return true;
    }
    if (tok === '--git-dir' || tok === '--work-tree' || tok === '--namespace') {
      if (idx + 1 >= tokens.length) {
        return true;
      }
      idx += 2;
      continue;
    }
    if (tok.startsWith('-')) {
      idx += 1;
      continue;
    }
    if (GIT_MUTATING_SUBCOMMANDS.has(tok) || tok === 'alias' || tok === 'config' || tok === 'submodule') {
      return true;
    }
    if (tok === 'stash') {
      const next = tokens[idx + 1];
      if (!next || isObfuscatedToken(next, toolName)) {
        return true;
      }
      const lowerNext = next.toLowerCase();
      return lowerNext !== 'list' && lowerNext !== 'show';
    }
    if (tok === 'worktree') {
      const next = tokens[idx + 1];
      if (!next || isObfuscatedToken(next, toolName)) {
        return true;
      }
      return next.toLowerCase() !== 'list';
    }
    if (tok === 'branch' || tok === 'tag') {
      return tokens
        .slice(idx + 1)
        .some((arg) => isObfuscatedToken(arg, toolName) || /^-(?:[dDmM]|-delete|-move|-copy)$/.test(arg));
    }
    return false;
  }
  return false;
}

function getPackageManagerMutatingSet(head: string): ReadonlySet<string> | undefined {
  if (JS_PKG_MANAGERS.has(head) || SYSTEM_PKG_MANAGERS.has(head)) {
    return JS_PKG_MUTATING_SUBCOMMANDS;
  }
  if (head === 'cargo') {
    return CARGO_MUTATING_SUBCOMMANDS;
  }
  return undefined;
}

function isMutatingSedInvocation(tokens: readonly string[], toolName: ShellKind): boolean {
  let quotedCount = 0;
  for (let i = 1; i < tokens.length; i += 1) {
    const arg = tokens[i];
    if (/^-[a-z]*i/i.test(arg) || arg === '--in-place' || arg.startsWith('--in-place=')) {
      return true;
    }
    if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
      return true;
    }
    if (arg.toLowerCase().includes('__str__')) {
      quotedCount += 1;
      const prev = tokens[i - 1];
      const precededBySafeScriptFlag =
        prev === '-n' || prev === '--quiet' || prev === '--silent' || prev === '-e' || prev === '--expression';
      if (arg.toLowerCase() !== '__str__' || quotedCount > 1 || !precededBySafeScriptFlag) {
        return true;
      }
    }
  }
  return false;
}

function isMutatingFindInvocation(tokens: readonly string[], toolName: ShellKind): boolean {
  for (let i = 1; i < tokens.length; i += 1) {
    const arg = tokens[i];
    if (FIND_MUTATING_FLAGS.has(arg)) {
      return true;
    }
    if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
      return true;
    }
    if (arg.toLowerCase().includes('__str__')) {
      const prev = tokens[i - 1];
      if (arg.toLowerCase() !== '__str__' || !FIND_QUOTED_ARG_PREDECESSORS.has(prev)) {
        return true;
      }
    }
  }
  return false;
}

const TAR_SAFE_LONG_FLAGS = new Set([
  '--list',
  '--verbose',
  '--version',
  '--help',
  '--file',
  '--gzip',
  '--gunzip',
  '--bzip2',
  '--xz',
  '--zstd',
  '--auto-compress',
]);

function isMutatingTarInvocation(tokens: readonly string[], toolName: ShellKind): boolean {
  let expectFile = false;
  for (let i = 1; i < tokens.length; i += 1) {
    const arg = tokens[i];
    const isFileArg = expectFile;
    expectFile = false;

    if (isObfuscatedToken(arg, toolName, { allowStrMask: isFileArg })) {
      return true;
    }
    if (isFileArg) {
      continue;
    }
    if (arg.startsWith('--')) {
      if (arg.startsWith('--file=')) {
        continue;
      }
      if (arg === '--file') {
        expectFile = true;
        continue;
      }
      if (TAR_SAFE_LONG_FLAGS.has(arg)) {
        continue;
      }
      return true;
    }
    if (arg.startsWith('-')) {
      if (!/^-[tvzjJaJf]+$/.test(arg)) {
        return true;
      }
      if (arg.endsWith('f')) {
        expectFile = true;
      }
      continue;
    }
    if (i === 1) {
      if (!/^[tvzjJaJf]+$/.test(arg)) {
        return true;
      }
      if (arg.endsWith('f')) {
        expectFile = true;
      }
    }
  }
  return false;
}

function isAllowedHttpMethod(method: string | undefined, toolName: ShellKind): boolean {
  if (!method || isObfuscatedToken(method, toolName)) {
    return false;
  }
  const upper = method.toUpperCase();
  return upper === 'GET' || upper === 'HEAD';
}

function isMutatingWgetInvocation(tokens: readonly string[], toolName: ShellKind): boolean {
  let explicitNoWrite = false;
  let positionalCount = 0;
  let hasStrPositional = false;

  for (let i = 1; i < tokens.length; i += 1) {
    const arg = tokens[i];
    if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
      return true;
    }

    if (/^--(?:post-data|post-file|body-data|body-file)(?:=|$)/i.test(arg)) {
      return true;
    }
    if (arg === '--method') {
      if (!isAllowedHttpMethod(tokens[i + 1], toolName)) {
        return true;
      }
      i += 1;
      continue;
    }
    if (/^--method=/i.test(arg)) {
      if (!isAllowedHttpMethod(arg.slice('--method='.length), toolName)) {
        return true;
      }
      continue;
    }
    if (arg === '--spider' || arg === '--version' || arg === '-V' || arg === '--help' || arg === '-h') {
      explicitNoWrite = true;
      continue;
    }
    if (arg === '-O' || arg === '--output-document') {
      if (tokens[i + 1] !== '-') {
        return true;
      }
      explicitNoWrite = true;
      i += 1;
      continue;
    }
    if (/^--output-document=/i.test(arg)) {
      if (arg.slice('--output-document='.length) !== '-') {
        return true;
      }
      explicitNoWrite = true;
      continue;
    }

    if (arg.startsWith('-') && !arg.startsWith('--')) {
      if (arg.includes('o')) {
        return true;
      }
      const oIdx = arg.indexOf('O');
      if (oIdx >= 1) {
        const suffix = arg.slice(oIdx + 1);
        if (suffix === '-') {
          explicitNoWrite = true;
          continue;
        }
        if (suffix === '') {
          if (tokens[i + 1] !== '-') {
            return true;
          }
          explicitNoWrite = true;
          i += 1;
          continue;
        }
        return true;
      }
      continue;
    }

    if (!arg.startsWith('-')) {
      positionalCount += 1;
      if (arg.toLowerCase().includes('__str__')) {
        hasStrPositional = true;
      }
    }
  }

  if (!explicitNoWrite || (hasStrPositional && positionalCount > 1)) {
    return true;
  }
  return false;
}

function isMutatingCurlInvocation(tokens: readonly string[], toolName: ShellKind): boolean {
  let positionalCount = 0;
  let hasStrPositional = false;

  for (let i = 1; i < tokens.length; i += 1) {
    const arg = tokens[i];
    if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
      return true;
    }

    if (arg.startsWith('--')) {
      if (
        /^--(?:output|remote-name|remote-name-all|dump-header|trace|trace-ascii|config|upload-file|data|data-raw|data-binary|data-urlencode|data-ascii|json|form|form-string)(?:=|$)/i.test(
          arg,
        )
      ) {
        return true;
      }
      if (arg === '--request') {
        if (!isAllowedHttpMethod(tokens[i + 1], toolName)) {
          return true;
        }
        i += 1;
        continue;
      }
      if (/^--request=/i.test(arg)) {
        if (!isAllowedHttpMethod(arg.slice('--request='.length), toolName)) {
          return true;
        }
        continue;
      }
      if (arg === '--header' || arg === '--user-agent') {
        if (i + 1 >= tokens.length) {
          return true;
        }
        i += 1;
      }
      continue;
    }

    if (arg.startsWith('-') && arg.length > 1) {
      for (let j = 1; j < arg.length; j += 1) {
        const flag = arg[j];
        if ('oOdFTKD'.includes(flag)) {
          return true;
        }
        if (flag === 'X') {
          const inlineMethod = arg.slice(j + 1);
          if (inlineMethod.length > 0) {
            if (!isAllowedHttpMethod(inlineMethod, toolName)) {
              return true;
            }
          } else {
            if (!isAllowedHttpMethod(tokens[i + 1], toolName)) {
              return true;
            }
            i += 1;
          }
          break;
        }
        if (flag === 'H' || flag === 'A') {
          if (j === arg.length - 1) {
            if (i + 1 >= tokens.length) {
              return true;
            }
            i += 1;
          }
          break;
        }
      }
      continue;
    }

    if (!arg.startsWith('-')) {
      positionalCount += 1;
      if (arg.toLowerCase().includes('__str__')) {
        hasStrPositional = true;
      }
    }
  }

  return hasStrPositional && positionalCount > 1;
}

function isMutatingPwshWebInvocation(tokens: readonly string[], toolName: ShellKind): boolean {
  let positionalCount = 0;
  let hasStrPositional = false;

  for (let i = 1; i < tokens.length; i += 1) {
    const arg = tokens[i];
    if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
      return true;
    }
    if (/^-(?:outfile|body|infile)(?::|$)/i.test(arg)) {
      return true;
    }
    if (/^-method$/i.test(arg)) {
      if (!isAllowedHttpMethod(tokens[i + 1], toolName)) {
        return true;
      }
      i += 1;
      continue;
    }
    if (/^-method:/i.test(arg)) {
      if (!isAllowedHttpMethod(arg.slice('-method:'.length), toolName)) {
        return true;
      }
      continue;
    }
    if (/^-(?:uri|headers|useragent|contenttype)$/i.test(arg)) {
      if (i + 1 >= tokens.length) {
        return true;
      }
      if (/^-uri$/i.test(arg)) {
        positionalCount += 1;
        if (tokens[i + 1].toLowerCase().includes('__str__')) {
          hasStrPositional = true;
        }
      }
      i += 1;
      continue;
    }
    if (!arg.startsWith('-')) {
      positionalCount += 1;
      if (arg.toLowerCase().includes('__str__')) {
        hasStrPositional = true;
      }
    }
  }

  return hasStrPositional && positionalCount > 1;
}

function isMutatingHttpFetchInvocation(
  head: 'curl' | 'invoke-webrequest' | 'iwr' | 'wget',
  tokens: readonly string[],
  toolName: ShellKind,
): boolean {
  if (head === 'wget') {
    return isMutatingWgetInvocation(tokens, toolName);
  }
  if (head === 'curl') {
    return isMutatingCurlInvocation(tokens, toolName);
  }
  return isMutatingPwshWebInvocation(tokens, toolName);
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
    return isMutatingGitInvocation(tokens, toolName);
  }

  const pkgMutatingSubcommands = getPackageManagerMutatingSet(normalizedHead);
  if (pkgMutatingSubcommands) {
    const rawSub = tokens[1];
    if (rawSub !== undefined && isObfuscatedToken(rawSub, toolName)) {
      return true;
    }
    const sub = rawSub?.toLowerCase();
    if (sub !== undefined && pkgMutatingSubcommands.has(sub)) {
      return true;
    }
    if (!INTERPRETER_HEADS.has(normalizedHead)) {
      return false;
    }
  }

  if (NESTED_SHELL_HEADS.has(normalizedHead) || INTERPRETER_HEADS.has(normalizedHead)) {
    return !(tokens.length === 1 || (tokens.length === 2 && SAFE_INSPECTION_FLAGS.has(tokens[1])));
  }

  if (normalizedHead === 'sed') {
    return isMutatingSedInvocation(tokens, toolName);
  }
  if (normalizedHead === 'find') {
    return isMutatingFindInvocation(tokens, toolName);
  }
  if (normalizedHead === 'tar') {
    return isMutatingTarInvocation(tokens, toolName);
  }
  if (
    normalizedHead === 'curl' ||
    normalizedHead === 'invoke-webrequest' ||
    normalizedHead === 'iwr' ||
    normalizedHead === 'wget'
  ) {
    return isMutatingHttpFetchInvocation(normalizedHead, tokens, toolName);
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

  const { masked: unquoted, substitutions, hasUnclosed } = scanShellLexemes(trimmed, toolName);
  if (hasUnclosed) {
    return true;
  }
  for (const nested of substitutions) {
    if (isMutatingShellCommand(toolName, nested, depth + 1)) {
      return true;
    }
  }

  if (DOTNET_FILE_WRITE_PATTERN.test(unquoted) || hasFileRedirection(unquoted)) {
    return true;
  }

  for (const segment of splitSegments(unquoted, toolName)) {
    if (isMutatingSegment(toolName, segment)) {
      return true;
    }
  }

  return false;
}
