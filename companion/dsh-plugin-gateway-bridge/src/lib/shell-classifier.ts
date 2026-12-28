import {
  extractCommandTokens,
  hasFileRedirection,
  scanShellLexemes,
  splitSegmentEntries,
  type ShellKind,
  type ShellSegmentEntry,
} from './shell-lex.js';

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
  'eval',
  'exec',
  'source',
  '.',
  'xargs',
  'sudo',
  'doas',
  'su',
  'pkexec',
  'coproc',
  'alias',
  'shopt',
  'robocopy',
  'xcopy',
  'wsl',
  'gzip',
  'gunzip',
  'zip',
  'rsync',
  'bzip2',
  'bunzip2',
  'xz',
  'unxz',
  'lzma',
  'unlzma',
  '7z',
  '7za',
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
  'gcm',
  'get-command',
  'iex',
  'invoke-expression',
  'icm',
  'invoke-command',
  'start-process',
  'saps',
  'start',
  '.',
  'sudo',
  'doas',
  'su',
  'pkexec',
  'sal',
  'set-alias',
  'gal',
  'get-alias',
  'new-alias',
  'nal',
  'invoke-item',
  'ii',
  'robocopy',
  'xcopy',
  'wsl',
  'gzip',
  'gunzip',
  'zip',
  'unzip',
  'rsync',
  'add-type',
  'bzip2',
  'bunzip2',
  'xz',
  'unxz',
  'lzma',
  'unlzma',
  '7z',
  '7za',
]);

const GIT_READ_ONLY_SUBCOMMANDS = new Set([
  'status',
  'diff',
  'log',
  'show',
  'grep',
  'rev-parse',
  'describe',
  'ls-files',
  'ls-tree',
  'cat-file',
  'blame',
  'shortlog',
  'whatchanged',
  'merge-base',
  'check-ignore',
]);

const GIT_BRANCH_SAFE_FLAGS = new Set([
  '-l',
  '--list',
  '-a',
  '--all',
  '-r',
  '--remotes',
  '-v',
  '-vv',
  '--verbose',
  '--show-current',
  '--color',
  '--no-color',
  '--column',
  '--no-column',
  '--abbrev',
  '--no-abbrev',
  '--merged',
  '--no-merged',
]);

const GIT_CONFIG_QUERY_FLAGS = new Set(['--get', '--get-all', '--list', '-l']);
const GIT_CONFIG_SCOPE_FLAGS = new Set([
  '--local',
  '--global',
  '--system',
  '--worktree',
  '--show-origin',
  '--show-scope',
  '--name-only',
  '-z',
  '--null',
]);

const SAFE_BIN_INSPECTION_COMMANDS = new Set([
  'ls',
  'cat',
  'head',
  'tail',
  'grep',
  'rg',
  'fd',
  'find',
  'sed',
  'awk',
  'gawk',
  'mawk',
  'nawk',
  'git',
  'echo',
  'printf',
  'pwd',
  'id',
  'whoami',
  'uname',
  'which',
  'true',
  'false',
  'test',
  'wc',
  'sort',
  'uniq',
  'cut',
  'tr',
  'diff',
  'stat',
  'file',
  'readlink',
  'realpath',
  'basename',
  'dirname',
  'date',
  'ps',
  'df',
  'du',
  'curl',
  'wget',
  'tar',
]);

const AWK_HEADS = new Set(['awk', 'gawk', 'mawk', 'nawk']);
const WRAPPER_HEADS = new Set(['command', 'builtin', 'env', 'nohup', 'nice', 'timeout', 'time']);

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

const PWSH_SAFE_CALL_HEADS = new Set(['get-content', 'gc', 'select-string', 'sls', 'test-path']);
const ENV_ASSIGN_BUILTINS = new Set(['export', 'declare', 'typeset', 'setenv']);
const BENIGN_ENV_VAR_NAMES = new Set([
  'LANG',
  'LC_ALL',
  'LC_CTYPE',
  'LC_MESSAGES',
  'TZ',
  'NO_COLOR',
  'TERM',
  'CI',
  'CLICOLOR',
]);

function isBenignEnvVarName(name: string): boolean {
  return BENIGN_ENV_VAR_NAMES.has(name) || /^LC_[A-Z0-9_]+$/.test(name);
}

function isMutatingEnvBuiltin(tokens: readonly string[], toolName: ShellKind): boolean {
  const head = tokens[0].toLowerCase();
  if (tokens.length === 1) {
    return false;
  }
  if (head === 'setenv') {
    if (tokens.length !== 3) {
      return true;
    }
    const varName = tokens[1];
    const val = tokens[2];
    if (
      varName.startsWith('-') ||
      isObfuscatedToken(varName, toolName) ||
      isObfuscatedToken(val, toolName, { allowStrMask: true })
    ) {
      return true;
    }
    return !isBenignEnvVarName(varName);
  }

  for (let i = 1; i < tokens.length; i += 1) {
    const arg = tokens[i];
    if (arg.startsWith('-') || isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
      return true;
    }
    const match = /^([A-Za-z_][A-Za-z0-9_]*)=/.exec(arg);
    if (!match || !isBenignEnvVarName(match[1])) {
      return true;
    }
  }
  return false;
}

function isObfuscatedToken(
  token: string,
  toolName: ShellKind,
  options: { allowStrMask?: boolean } = {},
): boolean {
  const lower = token.toLowerCase();
  if (lower.includes('__str__')) {
    if (!options.allowStrMask || lower !== '__str__') {
      return true;
    }
  }
  return (
    lower.includes('__sub__') ||
    lower.includes('$') ||
    (toolName === 'bash' && lower.includes('\\')) ||
    (toolName === 'pwsh' && lower.includes('`'))
  );
}

function isMutatingGitInvocation(
  tokens: readonly string[],
  tokenLiterals: readonly string[][],
  toolName: ShellKind,
): boolean {
  let idx = 1;
  while (idx < tokens.length) {
    const rawTok = tokens[idx];
    if (isObfuscatedToken(rawTok, toolName)) {
      return true;
    }
    if (rawTok === '-C') {
      if (idx + 1 >= tokens.length || isObfuscatedToken(tokens[idx + 1], toolName, { allowStrMask: true })) {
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
      if (idx + 1 >= tokens.length || isObfuscatedToken(tokens[idx + 1], toolName, { allowStrMask: true })) {
        return true;
      }
      idx += 2;
      continue;
    }
    if (tok.startsWith('--git-dir=') || tok.startsWith('--work-tree=') || tok.startsWith('--namespace=')) {
      idx += 1;
      continue;
    }
    if (
      tok === '-p' ||
      tok === '--paginate' ||
      tok === '-P' ||
      tok === '--no-pager' ||
      tok === '--bare' ||
      tok === '--no-replace-objects' ||
      tok === '--literal-pathspecs' ||
      tok === '--glob-pathspecs' ||
      tok === '--noglob-pathspecs' ||
      tok === '--icase-pathspecs' ||
      tok === '--no-optional-locks' ||
      tok === '--version' ||
      tok === '-v' ||
      tok === '--help' ||
      tok === '-h'
    ) {
      idx += 1;
      continue;
    }
    if (tok.startsWith('-')) {
      return true;
    }

    const rest = tokens.slice(idx + 1);
    if (GIT_READ_ONLY_SUBCOMMANDS.has(tok)) {
      for (let offset = 0; offset < rest.length; offset += 1) {
        const arg = rest[offset];
        const tokIndex = idx + 1 + offset;
        const lowerArg = arg.toLowerCase();
        const isAllowedNamedStrFlag = /^(?:--grep=|--author=|--committer=|--format=|--pretty=)__str__$/i.test(
          lowerArg,
        );
        if (!isAllowedNamedStrFlag && isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
          return true;
        }
        if (lowerArg === '--output' || lowerArg.startsWith('--output=')) {
          return true;
        }
        if (lowerArg.includes('__str__')) {
          if (arg === '__STR__') {
            if (tokenLiterals[tokIndex]?.length !== 1) {
              return true;
            }
            const decoded = decodeShellLiteral(tokenLiterals[tokIndex][0], toolName).toLowerCase();
            if (decoded.startsWith('-')) {
              return true;
            }
          } else if (!isAllowedNamedStrFlag) {
            return true;
          }
        }
      }
      return false;
    }

    if (tok === 'branch') {
      for (const arg of rest) {
        if (isObfuscatedToken(arg, toolName)) {
          return true;
        }
        const lowerArg = arg.toLowerCase();
        if (
          GIT_BRANCH_SAFE_FLAGS.has(lowerArg) ||
          lowerArg.startsWith('--color=') ||
          lowerArg.startsWith('--sort=') ||
          lowerArg.startsWith('--format=') ||
          lowerArg.startsWith('--abbrev=')
        ) {
          continue;
        }
        return true;
      }
      return false;
    }

    if (tok === 'tag') {
      let hasListOrVerify = false;
      let hasPositional = false;
      for (const arg of rest) {
        if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
          return true;
        }
        const lowerArg = arg.toLowerCase();
        if (lowerArg === '-l' || lowerArg === '--list' || lowerArg === '-v' || lowerArg === '--verify') {
          hasListOrVerify = true;
          continue;
        }
        if (
          lowerArg === '-i' ||
          lowerArg === '--ignore-case' ||
          lowerArg === '--color' ||
          lowerArg === '--no-color' ||
          lowerArg.startsWith('--color=') ||
          lowerArg.startsWith('--sort=') ||
          lowerArg.startsWith('--format=') ||
          /^-n\d*$/.test(lowerArg)
        ) {
          continue;
        }
        if (lowerArg.startsWith('-')) {
          return true;
        }
        hasPositional = true;
      }
      return hasPositional && !hasListOrVerify;
    }

    if (tok === 'remote') {
      let subcommand: string | undefined;
      for (const arg of rest) {
        if (isObfuscatedToken(arg, toolName)) {
          return true;
        }
        const lowerArg = arg.toLowerCase();
        if (!subcommand) {
          if (lowerArg === '-v' || lowerArg === '--verbose') {
            continue;
          }
          if (lowerArg.startsWith('-')) {
            return true;
          }
          subcommand = lowerArg;
          continue;
        }
      }
      if (!subcommand) {
        return false;
      }
      return subcommand !== 'show' && subcommand !== 'get-url';
    }

    if (tok === 'config') {
      let hasQueryFlag = false;
      let positionalCount = 0;
      for (const arg of rest) {
        if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
          return true;
        }
        const lowerArg = arg.toLowerCase();
        if (GIT_CONFIG_QUERY_FLAGS.has(lowerArg)) {
          hasQueryFlag = true;
          continue;
        }
        if (GIT_CONFIG_SCOPE_FLAGS.has(lowerArg)) {
          continue;
        }
        if (lowerArg.startsWith('-')) {
          return true;
        }
        positionalCount += 1;
      }
      if (!hasQueryFlag) {
        return true;
      }
      return positionalCount > 2;
    }

    return true;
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

function scanSedDelimitedPart(script: string, start: number, delim: string, allowBrackets: boolean): number {
  let i = start;
  const len = script.length;
  while (i < len) {
    const ch = script[i];
    if (ch === '\\') {
      if (i + 1 >= len) {
        return -1;
      }
      i += 2;
      continue;
    }
    if (allowBrackets && ch === '[' && delim !== '[') {
      i += 1;
      if (i < len && script[i] === '^') {
        i += 1;
      }
      if (i < len && script[i] === ']') {
        i += 1;
      }
      while (i < len && script[i] !== ']') {
        if (script[i] === '[' && (script[i + 1] === ':' || script[i + 1] === '.' || script[i + 1] === '=')) {
          const kind = script[i + 1];
          const closePos = script.indexOf(`${kind}]`, i + 2);
          if (closePos >= 0) {
            i = closePos + 2;
            continue;
          }
        }
        i += 1;
      }
      if (i >= len) {
        return -1;
      }
      i += 1;
      continue;
    }
    if (ch === delim) {
      return i + 1;
    }
    i += 1;
  }
  return -1;
}

function isMutatingSedScript(script: string): boolean {
  let i = 0;
  const len = script.length;

  while (i < len) {
    while (i < len && /[\s;{}]/.test(script[i])) {
      i += 1;
    }
    if (i >= len) {
      break;
    }
    if (script[i] === '#') {
      while (i < len && script[i] !== '\n') {
        i += 1;
      }
      continue;
    }
    if (script[i] === ':') {
      while (i < len && !/[\s;\n]/.test(script[i])) {
        i += 1;
      }
      continue;
    }

    // Consume optional sed address range (numbers, $, /.../, \c...c, ,, +, ~, !)
    while (i < len) {
      const ch = script[i];
      if (/[\d$,+~!\s]/.test(ch)) {
        i += 1;
        continue;
      }
      if (ch === '/' || ch === '\\') {
        const delim = ch === '\\' ? script[i + 1] : '/';
        const patStart = i + (ch === '\\' ? 2 : 1);
        if (!delim) {
          return true;
        }
        const nextIdx = scanSedDelimitedPart(script, patStart, delim, true);
        if (nextIdx < 0) {
          return true;
        }
        i = nextIdx;
        continue;
      }
      break;
    }

    while (i < len && /\s/.test(script[i])) {
      i += 1;
    }
    if (i >= len) {
      break;
    }

    const cmd = script[i];
    i += 1;
    if (cmd === ';' || cmd === '}' || cmd === '{') {
      continue;
    }
    if (cmd === 'e' || cmd === 'w' || cmd === 'W') {
      return true;
    }
    if (cmd === 's' || cmd === 'y') {
      const delim = script[i];
      if (!delim) {
        return true;
      }
      i += 1;
      for (let part = 0; part < 2; part += 1) {
        const nextIdx = scanSedDelimitedPart(script, i, delim, cmd === 's' && part === 0);
        if (nextIdx < 0) {
          return true;
        }
        i = nextIdx;
      }
      if (cmd === 's') {
        let flags = '';
        while (i < len && /[a-zA-Z0-9]/.test(script[i])) {
          flags += script[i];
          i += 1;
        }
        if (/[ewW]/.test(flags)) {
          return true;
        }
      }
      continue;
    }
    if (cmd === 'a' || cmd === 'i' || cmd === 'c') {
      while (i < len) {
        if (script[i] === '\\' && script[i + 1] === '\n') {
          i += 2;
          continue;
        }
        if (script[i] === '\n') {
          i += 1;
          break;
        }
        i += 1;
      }
      continue;
    }
    if (cmd === 'b' || cmd === 't' || cmd === 'T' || cmd === 'r' || cmd === 'R') {
      while (i < len && script[i] !== ';' && script[i] !== '\n') {
        i += 1;
      }
      continue;
    }
  }

  return false;
}

function isMutatingSedInvocation(
  tokens: readonly string[],
  tokenLiterals: readonly string[][],
  toolName: ShellKind,
): boolean {
  if (tokens.length === 2 && SAFE_INSPECTION_FLAGS.has(tokens[1])) {
    return false;
  }

  let sawScript = false;
  for (let i = 1; i < tokens.length; i += 1) {
    const arg = tokens[i];
    if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
      return true;
    }

    if (arg === '--') {
      continue;
    }

    if (arg.startsWith('--')) {
      if (arg === '--in-place' || arg.startsWith('--in-place=') || arg === '--file' || arg.startsWith('--file=')) {
        return true;
      }
      if (
        arg === '--quiet' ||
        arg === '--silent' ||
        arg === '--regexp-extended' ||
        arg === '--posix' ||
        arg === '--separate' ||
        arg === '--zero-terminated' ||
        arg === '--null-data' ||
        arg === '--unbuffered' ||
        arg === '--version' ||
        arg === '--help'
      ) {
        continue;
      }
      if (arg === '--expression') {
        const nextTok = tokens[i + 1];
        if (!nextTok || isObfuscatedToken(nextTok, toolName, { allowStrMask: true })) {
          return true;
        }
        if (nextTok.toLowerCase().includes('__str__') && (nextTok !== '__STR__' || tokenLiterals[i + 1]?.length !== 1)) {
          return true;
        }
        const script = nextTok === '__STR__' ? decodeShellLiteral(tokenLiterals[i + 1][0], toolName) : nextTok;
        if (
          nextTok === '__STR__' &&
          (isPwshBacktickLiteral(tokenLiterals[i + 1][0], toolName) || script.startsWith('-'))
        ) {
          return true;
        }
        if (isMutatingSedScript(script)) {
          return true;
        }
        sawScript = true;
        i += 1;
        continue;
      }
      if (arg.startsWith('--expression=')) {
        const rhs = arg.slice('--expression='.length);
        if (rhs.toLowerCase().includes('__str__') && (rhs !== '__STR__' || tokenLiterals[i]?.length !== 1)) {
          return true;
        }
        const script = rhs === '__STR__' ? decodeShellLiteral(tokenLiterals[i][0], toolName) : rhs;
        if (rhs === '__STR__' && isPwshBacktickLiteral(tokenLiterals[i][0], toolName)) {
          return true;
        }
        if (isMutatingSedScript(script)) {
          return true;
        }
        sawScript = true;
        continue;
      }
      return true;
    }

    if (arg.startsWith('-') && arg.length > 1) {
      const flags = arg.slice(1);
      for (let f = 0; f < flags.length; f += 1) {
        const ch = flags[f];
        if (ch === 'i' || ch === 'f') {
          return true;
        }
        if (ch === 'e') {
          const inlineScript = flags.slice(f + 1);
          if (inlineScript.length > 0) {
            if (inlineScript.toLowerCase().includes('__str__')) {
              return true;
            }
            if (isMutatingSedScript(inlineScript)) {
              return true;
            }
            sawScript = true;
            break;
          }
          const nextTok = tokens[i + 1];
          if (!nextTok || isObfuscatedToken(nextTok, toolName, { allowStrMask: true })) {
            return true;
          }
          if (nextTok.toLowerCase().includes('__str__') && (nextTok !== '__STR__' || tokenLiterals[i + 1]?.length !== 1)) {
            return true;
          }
          const script = nextTok === '__STR__' ? decodeShellLiteral(tokenLiterals[i + 1][0], toolName) : nextTok;
          if (
            nextTok === '__STR__' &&
            (isPwshBacktickLiteral(tokenLiterals[i + 1][0], toolName) || script.startsWith('-'))
          ) {
            return true;
          }
          if (isMutatingSedScript(script)) {
            return true;
          }
          sawScript = true;
          i += 1;
          break;
        }
        if (!'nrEszuvh'.includes(ch)) {
          return true;
        }
      }
      continue;
    }

    if (!sawScript) {
      if (arg.toLowerCase().includes('__str__') && (arg !== '__STR__' || tokenLiterals[i]?.length !== 1)) {
        return true;
      }
      const script = arg === '__STR__' ? decodeShellLiteral(tokenLiterals[i][0], toolName) : arg;
      if (arg === '__STR__' && (script.startsWith('-') || isPwshBacktickLiteral(tokenLiterals[i][0], toolName))) {
        return true;
      }
      if (isMutatingSedScript(script)) {
        return true;
      }
      sawScript = true;
      continue;
    }

    if (arg.toLowerCase().includes('__str__')) {
      if (arg !== '__STR__' || tokenLiterals[i]?.length !== 1) {
        return true;
      }
      if (decodeShellLiteral(tokenLiterals[i][0], toolName).startsWith('-')) {
        return true;
      }
    }
  }

  return !sawScript;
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

    if (/^--(?:post-data|post-file|body-data|body-file|output-file|append-output)(?:=|$)/i.test(arg)) {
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
      if (arg.includes('o') || arg.includes('a')) {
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

function isMutatingCurlInvocation(
  tokens: readonly string[],
  tokenLiterals: readonly string[][],
  toolName: ShellKind,
): boolean {
  let positionalCount = 0;
  let hasStrPositional = false;

  for (let i = 1; i < tokens.length; i += 1) {
    const rawArg = tokens[i];
    if (isObfuscatedToken(rawArg, toolName, { allowStrMask: true })) {
      return true;
    }

    let arg = rawArg;
    let fromQuoted = false;
    if (rawArg === '__STR__') {
      if (tokenLiterals[i]?.length !== 1) {
        return true;
      }
      const decoded = decodeShellLiteral(tokenLiterals[i][0], toolName);
      if (decoded.startsWith('-')) {
        arg = decoded;
        fromQuoted = true;
      }
    }

    if (arg.startsWith('--')) {
      if (
        /^--(?:output|remote-name|remote-name-all|dump-header|trace|trace-ascii|config|cookie-jar|stderr|etag-save|libcurl|create-dirs|upload-file|data|data-raw|data-binary|data-urlencode|data-ascii|json|form|form-string)(?:=|$)/i.test(
          arg,
        )
      ) {
        return true;
      }
      if (arg === '--url') {
        if (i + 1 >= tokens.length) {
          return true;
        }
        positionalCount += 1;
        if (tokens[i + 1].toLowerCase().includes('__str__')) {
          hasStrPositional = true;
        }
        i += 1;
        continue;
      }
      if (arg.startsWith('--url=')) {
        positionalCount += 1;
        if (arg.toLowerCase().includes('__str__')) {
          hasStrPositional = true;
        }
        continue;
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
        if ('oOdFTKDc'.includes(flag)) {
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

    if (!arg.startsWith('-') || fromQuoted) {
      positionalCount += 1;
      if (rawArg.toLowerCase().includes('__str__')) {
        hasStrPositional = true;
      }
    }
  }

  return hasStrPositional && positionalCount > 1;
}

function matchesPwshParamPrefix(paramLower: string, fullLower: string, minLen = 1): boolean {
  return paramLower.length >= minLen && paramLower.length <= fullLower.length && fullLower.startsWith(paramLower);
}

const PWSH_SAFE_SWITCH_PARAMS: ReadonlyArray<readonly [string, number]> = [
  ['usebasicparsing', 4],
  ['disablekeepalive', 2],
  ['usedefaultcredentials', 5],
  ['verbose', 2],
  ['debug', 2],
];

const PWSH_SAFE_VALUE_PARAMS: ReadonlyArray<readonly [string, number]> = [
  ['uri', 1],
  ['headers', 2],
  ['useragent', 5],
  ['contenttype', 2],
  ['timeoutsec', 2],
  ['maximumredirection', 2],
  ['erroraction', 2],
  ['warningaction', 2],
  ['informationaction', 5],
];

function isPwshWebParam(arg: string): boolean {
  const colonIdx = arg.indexOf(':');
  const rawName = (colonIdx >= 0 ? arg.slice(1, colonIdx) : arg.slice(1)).toLowerCase();
  if (!rawName) {
    return false;
  }
  return (
    matchesPwshParamPrefix(rawName, 'outfile', 1) ||
    matchesPwshParamPrefix(rawName, 'body', 1) ||
    matchesPwshParamPrefix(rawName, 'infile', 3) ||
    matchesPwshParamPrefix(rawName, 'method', 2) ||
    PWSH_SAFE_SWITCH_PARAMS.some(([name, minLen]) => matchesPwshParamPrefix(rawName, name, minLen)) ||
    PWSH_SAFE_VALUE_PARAMS.some(([name, minLen]) => matchesPwshParamPrefix(rawName, name, minLen))
  );
}

function isMutatingPwshWebInvocation(
  tokens: readonly string[],
  tokenLiterals: readonly string[][],
  toolName: ShellKind,
): boolean {
  let positionalCount = 0;
  let hasStrPositional = false;

  for (let i = 1; i < tokens.length; i += 1) {
    const rawArg = tokens[i];
    if (isObfuscatedToken(rawArg, toolName, { allowStrMask: true })) {
      return true;
    }

    let arg = rawArg;
    if (rawArg === '__STR__') {
      if (tokenLiterals[i]?.length !== 1) {
        return true;
      }
      const decoded = decodeShellLiteral(tokenLiterals[i][0], toolName);
      if (decoded.startsWith('-')) {
        arg = decoded;
      }
    }

    if (arg.startsWith('-')) {
      const colonIdx = arg.indexOf(':');
      const paramName = (colonIdx >= 0 ? arg.slice(1, colonIdx) : arg.slice(1)).toLowerCase();
      const inlineValue = colonIdx >= 0 ? arg.slice(colonIdx + 1) : undefined;

      if (
        !paramName ||
        matchesPwshParamPrefix(paramName, 'outfile', 1) ||
        matchesPwshParamPrefix(paramName, 'body', 1) ||
        matchesPwshParamPrefix(paramName, 'infile', 3)
      ) {
        return true;
      }

      if (matchesPwshParamPrefix(paramName, 'method', 2)) {
        if (inlineValue !== undefined) {
          if (!isAllowedHttpMethod(inlineValue, toolName)) {
            return true;
          }
          continue;
        }
        if (!isAllowedHttpMethod(tokens[i + 1], toolName)) {
          return true;
        }
        i += 1;
        continue;
      }

      if (PWSH_SAFE_SWITCH_PARAMS.some(([name, minLen]) => matchesPwshParamPrefix(paramName, name, minLen))) {
        if (inlineValue !== undefined && !/^(?:true|false|\$true|\$false|0|1)$/i.test(inlineValue)) {
          return true;
        }
        continue;
      }

      const matchedValueParam = PWSH_SAFE_VALUE_PARAMS.find(([name, minLen]) =>
        matchesPwshParamPrefix(paramName, name, minLen),
      );
      if (matchedValueParam) {
        const isUri = matchedValueParam[0] === 'uri';
        if (inlineValue !== undefined) {
          if (!inlineValue || isObfuscatedToken(inlineValue, toolName, { allowStrMask: true })) {
            return true;
          }
          if (isUri) {
            positionalCount += 1;
            if (rawArg.toLowerCase().includes('__str__')) {
              hasStrPositional = true;
            }
          }
          continue;
        }
        if (i + 1 >= tokens.length || isObfuscatedToken(tokens[i + 1], toolName, { allowStrMask: true })) {
          return true;
        }
        if (isUri) {
          positionalCount += 1;
          if (tokens[i + 1].toLowerCase().includes('__str__')) {
            hasStrPositional = true;
          }
        }
        i += 1;
        continue;
      }

      // Fail closed on any unrecognized or ambiguous parameter prefix
      return true;
    }

    positionalCount += 1;
    if (rawArg.toLowerCase().includes('__str__')) {
      hasStrPositional = true;
    }
  }

  return hasStrPositional && positionalCount > 1;
}

function isMutatingHttpFetchInvocation(
  head: 'curl' | 'invoke-webrequest' | 'iwr' | 'invoke-restmethod' | 'irm' | 'wget',
  tokens: readonly string[],
  tokenLiterals: readonly string[][],
  toolName: ShellKind,
): boolean {
  if (head === 'wget') {
    return isMutatingWgetInvocation(tokens, toolName);
  }
  if (head === 'curl') {
    if (
      toolName === 'pwsh' &&
      tokens.slice(1).some((tok, idx) => {
        const resolved =
          tok === '__STR__' && tokenLiterals[idx + 1]?.length === 1
            ? decodeShellLiteral(tokenLiterals[idx + 1][0], toolName)
            : tok;
        return resolved.startsWith('-') && !resolved.startsWith('--') && isPwshWebParam(resolved);
      })
    ) {
      return isMutatingPwshWebInvocation(tokens, tokenLiterals, toolName);
    }
    return isMutatingCurlInvocation(tokens, tokenLiterals, toolName);
  }
  return isMutatingPwshWebInvocation(tokens, tokenLiterals, toolName);
}

function mapSegmentTokenLiterals(segment: string, literals: readonly string[], remainingTokenCount: number): string[][] {
  const rawTokens = segment.split(/\s+/).filter((token) => token.length > 0);
  const perRawToken: string[][] = [];
  let litIdx = 0;

  for (const tok of rawTokens) {
    const count = tok.split('__STR__').length - 1;
    perRawToken.push(literals.slice(litIdx, litIdx + count));
    litIdx += count;
  }

  return perRawToken.slice(Math.max(0, rawTokens.length - remainingTokenCount));
}

function isPwshBacktickLiteral(raw: string, shellKind: ShellKind): boolean {
  return shellKind === 'pwsh' && raw.startsWith('"') && raw.includes('`');
}

function decodeShellLiteral(raw: string, shellKind: ShellKind = 'bash'): string {
  if (raw.startsWith("$'") && raw.endsWith("'") && raw.length >= 3) {
    const inner = raw.slice(2, -1);
    let out = '';
    for (let i = 0; i < inner.length; i += 1) {
      if (inner[i] !== '\\' || i + 1 >= inner.length) {
        out += inner[i];
        continue;
      }
      const next = inner[i + 1];
      if (next === 'x') {
        const hex = /^[0-9a-fA-F]{1,2}/.exec(inner.slice(i + 2))?.[0];
        if (hex) {
          out += String.fromCharCode(Number.parseInt(hex, 16));
          i += 1 + hex.length;
          continue;
        }
      } else if (next === 'u') {
        const hex = /^[0-9a-fA-F]{1,4}/.exec(inner.slice(i + 2))?.[0];
        if (hex) {
          out += String.fromCharCode(Number.parseInt(hex, 16));
          i += 1 + hex.length;
          continue;
        }
      } else if (next === 'U') {
        const hex = /^[0-9a-fA-F]{1,8}/.exec(inner.slice(i + 2))?.[0];
        if (hex) {
          const cp = Number.parseInt(hex, 16);
          out += cp <= 0x10ffff ? String.fromCodePoint(cp) : '';
          i += 1 + hex.length;
          continue;
        }
      } else if (/[0-7]/.test(next)) {
        const oct = /^[0-7]{1,3}/.exec(inner.slice(i + 1))?.[0];
        if (oct) {
          out += String.fromCharCode(Number.parseInt(oct, 8) & 0xff);
          i += oct.length;
          continue;
        }
      } else if (next === 'a') {
        out += '\x07';
        i += 1;
        continue;
      } else if (next === 'b') {
        out += '\b';
        i += 1;
        continue;
      } else if (next === 'e' || next === 'E') {
        out += '\x1b';
        i += 1;
        continue;
      } else if (next === 'f') {
        out += '\f';
        i += 1;
        continue;
      } else if (next === 'n') {
        out += '\n';
        i += 1;
        continue;
      } else if (next === 'r') {
        out += '\r';
        i += 1;
        continue;
      } else if (next === 't') {
        out += '\t';
        i += 1;
        continue;
      } else if (next === 'v') {
        out += '\v';
        i += 1;
        continue;
      } else if (next === '\\' || next === "'" || next === '"' || next === '?') {
        out += next;
        i += 1;
        continue;
      }
      out += '\\' + next;
      i += 1;
    }
    return out;
  }
  if (raw.startsWith("'") && raw.endsWith("'") && raw.length >= 2) {
    const inner = raw.slice(1, -1);
    return shellKind === 'pwsh' ? inner.replace(/''/g, "'") : inner;
  }
  if (raw.startsWith('"') && raw.endsWith('"') && raw.length >= 2) {
    const inner = raw.slice(1, -1);
    if (shellKind === 'pwsh') {
      const unquotedDoubles = inner.replace(/""/g, '"');
      let out = '';
      for (let i = 0; i < unquotedDoubles.length; i += 1) {
        if (unquotedDoubles[i] !== '`' || i + 1 >= unquotedDoubles.length) {
          out += unquotedDoubles[i];
          continue;
        }
        const next = unquotedDoubles[i + 1];
        if (next === 'n') {
          out += '\n';
        } else if (next === 'r') {
          out += '\r';
        } else if (next === 't') {
          out += '\t';
        } else if (next === '0') {
          out += '\0';
        } else if (next === 'a') {
          out += '\x07';
        } else if (next === 'b') {
          out += '\b';
        } else if (next === 'f') {
          out += '\f';
        } else if (next === 'v') {
          out += '\v';
        } else {
          out += next;
        }
        i += 1;
      }
      return out;
    }
    return inner.replace(/\\([\\"$`])/g, '$1');
  }
  return raw;
}

function isMutatingAwkScript(script: string): boolean {
  return (
    /\bsystem\s*\(/i.test(script) ||
    /\bgetline\b/i.test(script) ||
    /(?<![=!<>])>(?!=)|>>/.test(script) ||
    /(?<!\|)\|(?!\|)/.test(script) ||
    /\|&/.test(script) ||
    /@(?:load|include)\b/i.test(script) ||
    /\bfflush\s*\(/i.test(script)
  );
}

function isMutatingAwkInvocation(
  tokens: readonly string[],
  tokenLiterals: readonly string[][],
  toolName: ShellKind,
): boolean {
  if (tokens.length === 2 && SAFE_INSPECTION_FLAGS.has(tokens[1])) {
    return false;
  }

  let sawScript = false;
  for (let i = 1; i < tokens.length; i += 1) {
    const arg = tokens[i];
    if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
      return true;
    }

    if (arg === '--') {
      continue;
    }

    if (arg.startsWith('--')) {
      if (arg === '--version' || arg === '--help' || arg === '--posix' || arg === '--traditional' || arg === '--sandbox') {
        continue;
      }
      if (arg === '--field-separator' || arg === '--assign') {
        if (i + 1 >= tokens.length || isObfuscatedToken(tokens[i + 1], toolName, { allowStrMask: true })) {
          return true;
        }
        i += 1;
        continue;
      }
      if (arg.startsWith('--field-separator=') || arg.startsWith('--assign=')) {
        continue;
      }
      if (arg === '--source') {
        const nextTok = tokens[i + 1];
        if (!nextTok || nextTok !== '__STR__' || tokenLiterals[i + 1]?.length !== 1) {
          return true;
        }
        if (
          isPwshBacktickLiteral(tokenLiterals[i + 1][0], toolName) ||
          isMutatingAwkScript(decodeShellLiteral(tokenLiterals[i + 1][0], toolName))
        ) {
          return true;
        }
        sawScript = true;
        i += 1;
        continue;
      }
      if (arg.startsWith('--source=')) {
        if (arg !== '--source=__STR__' || tokenLiterals[i]?.length !== 1) {
          return true;
        }
        if (
          isPwshBacktickLiteral(tokenLiterals[i][0], toolName) ||
          isMutatingAwkScript(decodeShellLiteral(tokenLiterals[i][0], toolName))
        ) {
          return true;
        }
        sawScript = true;
        continue;
      }
      return true;
    }

    if (arg.startsWith('-') && arg.length > 1) {
      if (arg === '-V' || arg === '-h' || arg === '-b' || arg === '-c' || arg === '-P' || arg === '-n' || arg === '-r' || arg === '-S') {
        continue;
      }
      if (arg === '-F' || arg === '-v') {
        if (i + 1 >= tokens.length || isObfuscatedToken(tokens[i + 1], toolName, { allowStrMask: true })) {
          return true;
        }
        i += 1;
        continue;
      }
      if (arg.startsWith('-F') || arg.startsWith('-v')) {
        continue;
      }
      if (arg === '-e') {
        const nextTok = tokens[i + 1];
        if (!nextTok || nextTok !== '__STR__' || tokenLiterals[i + 1]?.length !== 1) {
          return true;
        }
        if (
          isPwshBacktickLiteral(tokenLiterals[i + 1][0], toolName) ||
          isMutatingAwkScript(decodeShellLiteral(tokenLiterals[i + 1][0], toolName))
        ) {
          return true;
        }
        sawScript = true;
        i += 1;
        continue;
      }
      return true;
    }

    if (!sawScript) {
      if (arg !== '__STR__' || tokenLiterals[i]?.length !== 1) {
        return true;
      }
      const script = decodeShellLiteral(tokenLiterals[i][0], toolName);
      if (
        isPwshBacktickLiteral(tokenLiterals[i][0], toolName) ||
        script.startsWith('-') ||
        isMutatingAwkScript(script)
      ) {
        return true;
      }
      sawScript = true;
      continue;
    }

    if (arg.toLowerCase().includes('__str__')) {
      if (arg !== '__STR__' || tokenLiterals[i]?.length !== 1) {
        return true;
      }
      if (decodeShellLiteral(tokenLiterals[i][0], toolName).startsWith('-')) {
        return true;
      }
    }
  }

  return !sawScript;
}

function hasSuspiciousPwshCallExpression(unquoted: string): boolean {
  let i = 0;
  while (i < unquoted.length) {
    if (unquoted[i] === '&') {
      let j = i + 1;
      while (j < unquoted.length && /\s/.test(unquoted[j])) {
        j += 1;
      }
      if (unquoted[j] === '(') {
        let depth = 1;
        const bodyStart = j + 1;
        j += 1;
        while (j < unquoted.length && depth > 0) {
          if (unquoted[j] === '(') {
            depth += 1;
          } else if (unquoted[j] === ')') {
            depth -= 1;
          }
          j += 1;
        }
        if (depth !== 0) {
          return true;
        }
        const innerTrimmed = unquoted.slice(bodyStart, j - 1).trim();
        if (
          !innerTrimmed ||
          /[;|&()]|__sub__|__str__|[$`]|(?:function|alias|variable|env):/i.test(innerTrimmed)
        ) {
          return true;
        }
        const innerHead = innerTrimmed.split(/\s+/)[0].toLowerCase().replace(/\.exe$/, '');
        if (!PWSH_SAFE_CALL_HEADS.has(innerHead)) {
          return true;
        }
        // Fail closed if trailing arguments follow `&(...)` before the next separator
        const cleanedAfter = unquoted
          .slice(j)
          .replace(/(?:^|(?<=[\s;|&({]))(?:\d+)?>&[012](?=$|[\s;|&)}])/g, ' ');
        const sepMatch = /[;|&}\r\n)]/.exec(cleanedAfter);
        const trailing = (sepMatch ? cleanedAfter.slice(0, sepMatch.index) : cleanedAfter).trim();
        if (trailing.length > 0) {
          return true;
        }
      }
    }
    i += 1;
  }
  return false;
}

function isMutatingSegment(toolName: ShellKind, entry: ShellSegmentEntry): boolean {
  const tokens = extractCommandTokens(entry.text, toolName);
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

  const isPathInvocation = head.includes('/') || head.includes('\\') || /^[a-z]:/i.test(head);
  if (isPathInvocation) {
    const isSafeSystemBin =
      toolName === 'bash' &&
      !head.includes('..') &&
      (head === `/bin/${normalizedHead}` || head === `/usr/bin/${normalizedHead}`) &&
      SAFE_BIN_INSPECTION_COMMANDS.has(normalizedHead);
    if (!isSafeSystemBin) {
      return true;
    }
  }

  if (
    normalizedHead.startsWith('-') ||
    normalizedHead.startsWith('__') ||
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

  if (WRAPPER_HEADS.has(normalizedHead) && tokens.length > 1) {
    return true;
  }

  if (toolName === 'bash' && POSIX_MUTATING_COMMANDS.has(normalizedHead)) {
    return true;
  }
  if (toolName === 'pwsh' && PWSH_MUTATING_COMMANDS.has(normalizedHead)) {
    return true;
  }

  if (toolName === 'pwsh' && (normalizedHead === 'gi' || normalizedHead === 'get-item')) {
    const tokenLiterals = mapSegmentTokenLiterals(entry.text, entry.literals, tokens.length);
    for (let i = 1; i < tokens.length; i += 1) {
      const arg = tokens[i];
      if (isObfuscatedToken(arg, toolName, { allowStrMask: true })) {
        return true;
      }
      if (arg.toLowerCase().includes('__str__')) {
        if (arg !== '__STR__' || tokenLiterals[i]?.length !== 1) {
          return true;
        }
        const decoded = decodeShellLiteral(tokenLiterals[i][0], toolName);
        if (/^(?:alias|function|variable|env):/i.test(decoded)) {
          return true;
        }
      } else if (/^(?:alias|function|variable|env):/i.test(arg)) {
        return true;
      }
    }
    return false;
  }

  if (toolName === 'bash' && ENV_ASSIGN_BUILTINS.has(normalizedHead)) {
    return isMutatingEnvBuiltin(tokens, toolName);
  }

  if (normalizedHead === 'git') {
    const tokenLiterals = mapSegmentTokenLiterals(entry.text, entry.literals, tokens.length);
    return isMutatingGitInvocation(tokens, tokenLiterals, toolName);
  }

  if (AWK_HEADS.has(normalizedHead)) {
    const tokenLiterals = mapSegmentTokenLiterals(entry.text, entry.literals, tokens.length);
    return isMutatingAwkInvocation(tokens, tokenLiterals, toolName);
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
    const tokenLiterals = mapSegmentTokenLiterals(entry.text, entry.literals, tokens.length);
    return isMutatingSedInvocation(tokens, tokenLiterals, toolName);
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
    normalizedHead === 'invoke-restmethod' ||
    normalizedHead === 'irm' ||
    normalizedHead === 'wget'
  ) {
    const tokenLiterals = mapSegmentTokenLiterals(entry.text, entry.literals, tokens.length);
    return isMutatingHttpFetchInvocation(normalizedHead, tokens, tokenLiterals, toolName);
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

  const { masked: unquoted, substitutions, hasUnclosed, literals } = scanShellLexemes(trimmed, toolName);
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

  if (toolName === 'pwsh' && hasSuspiciousPwshCallExpression(unquoted)) {
    return true;
  }

  for (const entry of splitSegmentEntries(unquoted, toolName, literals)) {
    if (isMutatingSegment(toolName, entry)) {
      return true;
    }
  }

  return false;
}
