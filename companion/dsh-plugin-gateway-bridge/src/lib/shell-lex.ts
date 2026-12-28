export type ShellKind = 'bash' | 'pwsh';

export interface ScanSpanResult {
  endIndex: number;
  unclosed: boolean;
}

export interface ShellLiteralSpan {
  maskedIndex: number;
  raw: string;
}

export interface ShellSegmentEntry {
  text: string;
  literals: string[];
}

export interface ShellLexResult {
  masked: string;
  substitutions: string[];
  hasUnclosed: boolean;
  literals: ShellLiteralSpan[];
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

function isCommentPredecessor(ch: string | undefined, shellKind: ShellKind): boolean {
  if (ch === undefined || /\s/.test(ch) || ';|&({'.includes(ch)) {
    return true;
  }
  return shellKind === 'pwsh' && ')}]'.includes(ch);
}

function skipLineComment(command: string, start: number): number {
  let j = start + 1;
  while (j < command.length && command[j] !== '\n' && command[j] !== '\r') {
    j += 1;
  }
  return j;
}

function scanPwshBlockComment(command: string, start: number): ScanSpanResult {
  const closeIdx = command.indexOf('#>', start + 2);
  if (closeIdx < 0) {
    return { endIndex: command.length, unclosed: true };
  }
  return { endIndex: closeIdx + 2, unclosed: false };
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
    if (ch === '#' && (i === start + 1 || isCommentPredecessor(command[i - 1], 'bash'))) {
      i = skipLineComment(command, i);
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

type CasePhase = 'expect_in' | 'pattern' | 'body';

interface CaseFrame {
  phase: CasePhase;
  baseDepth: number;
}

const COMMAND_PREFIX_KEYWORDS = new Set(['if', 'then', 'elif', 'else', 'while', 'until', 'do', '!', '{']);
const BASH_CONTROL_FLOW_PREFIXES = new Set([
  '!',
  'if',
  'then',
  'elif',
  'else',
  'fi',
  'while',
  'until',
  'do',
  'done',
  'esac',
]);

function isWordSeparator(ch: string): boolean {
  return /\s/.test(ch) || ';|&()<>'.includes(ch);
}

export function scanDollarParen(
  command: string,
  start: number,
  shellKind: ShellKind,
  substitutions?: string[],
): ScanSpanResult {
  let i = start + 2;
  let depth = 1;
  const caseStack: CaseFrame[] = [];
  let word = '';
  let wordDirty = false;
  let atCommandStart = true;

  const flushWord = () => {
    if (!word) {
      return;
    }
    const cleanWord = wordDirty ? '' : word;
    word = '';
    wordDirty = false;

    if (shellKind !== 'bash' || !cleanWord) {
      atCommandStart = false;
      return;
    }

    const topCase = caseStack[caseStack.length - 1];
    if (topCase && depth === topCase.baseDepth) {
      if (topCase.phase === 'expect_in') {
        if (cleanWord === 'in') {
          topCase.phase = 'pattern';
          atCommandStart = true;
          return;
        }
        atCommandStart = false;
        return;
      }
      if (topCase.phase === 'pattern' && cleanWord === 'esac') {
        caseStack.pop();
        atCommandStart = false;
        return;
      }
      if (topCase.phase === 'body' && atCommandStart && cleanWord === 'esac') {
        caseStack.pop();
        atCommandStart = false;
        return;
      }
    }

    if (atCommandStart && cleanWord === 'case') {
      caseStack.push({ phase: 'expect_in', baseDepth: depth });
      atCommandStart = false;
      return;
    }

    atCommandStart = atCommandStart && COMMAND_PREFIX_KEYWORDS.has(cleanWord);
  };

  while (i < command.length && depth > 0) {
    const ch = command[i];
    if ((shellKind === 'bash' && ch === '\\') || (shellKind === 'pwsh' && ch === '`')) {
      if (i + 1 >= command.length) {
        return { endIndex: command.length, unclosed: true };
      }
      wordDirty = true;
      word += ch + command[i + 1];
      i += 2;
      continue;
    }
    if (shellKind === 'pwsh' && ch === '<' && command[i + 1] === '#') {
      flushWord();
      const bc = scanPwshBlockComment(command, i);
      if (bc.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      i = bc.endIndex;
      continue;
    }
    if (ch === '#' && (i === start + 2 || isCommentPredecessor(command[i - 1], shellKind))) {
      flushWord();
      i = skipLineComment(command, i);
      continue;
    }
    if (shellKind === 'bash' && ch === '$' && command[i + 1] === "'") {
      const ansi = scanAnsiCSingleQuoted(command, i);
      if (ansi.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      wordDirty = true;
      i = ansi.endIndex;
      continue;
    }
    if (ch === "'") {
      const sq = scanSingleQuoted(command, i, shellKind);
      if (sq.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      wordDirty = true;
      i = sq.endIndex;
      continue;
    }
    if (ch === '"') {
      const dq = scanDoubleQuoted(command, i, shellKind);
      if (dq.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      wordDirty = true;
      i = dq.endIndex;
      continue;
    }
    if (ch === '$' && command[i + 1] === '(') {
      flushWord();
      const nested = scanDollarParen(command, i, shellKind);
      if (nested.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      wordDirty = true;
      atCommandStart = false;
      i = nested.endIndex;
      continue;
    }
    if (shellKind === 'bash' && ch === '`') {
      const bt = scanBashBacktick(command, i);
      if (bt.unclosed) {
        return { endIndex: command.length, unclosed: true };
      }
      wordDirty = true;
      atCommandStart = false;
      i = bt.endIndex;
      continue;
    }

    if (isWordSeparator(ch)) {
      flushWord();
      if (shellKind === 'bash') {
        const topCase = caseStack[caseStack.length - 1];
        if (ch === ';' && topCase && topCase.phase === 'body' && depth === topCase.baseDepth) {
          if (command[i + 1] === ';') {
            topCase.phase = 'pattern';
            atCommandStart = true;
            i += command[i + 2] === '&' ? 3 : 2;
            continue;
          }
          if (command[i + 1] === '&') {
            topCase.phase = 'pattern';
            atCommandStart = true;
            i += 2;
            continue;
          }
        }
        if (ch === '(') {
          if (topCase && topCase.phase === 'pattern' && depth === topCase.baseDepth) {
            i += 1;
            continue;
          }
          depth += 1;
          atCommandStart = true;
          i += 1;
          continue;
        }
        if (ch === ')') {
          if (topCase && topCase.phase === 'pattern' && depth === topCase.baseDepth) {
            topCase.phase = 'body';
            atCommandStart = true;
            i += 1;
            continue;
          }
          if (topCase && depth <= topCase.baseDepth) {
            return { endIndex: command.length, unclosed: true };
          }
          depth -= 1;
          if (depth === 0) {
            if (caseStack.length > 0) {
              return { endIndex: command.length, unclosed: true };
            }
            substitutions?.push(command.slice(start + 2, i));
            return { endIndex: i + 1, unclosed: false };
          }
          atCommandStart = false;
          i += 1;
          continue;
        }
        if (ch === ';' || ch === '&' || ch === '|' || ch === '\n' || ch === '\r') {
          atCommandStart = true;
        }
      } else {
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
      }
      i += 1;
      continue;
    }

    if (shellKind === 'bash' && (ch === '{' || ch === '}') && !word) {
      if (ch === '{' && atCommandStart) {
        atCommandStart = true;
      }
    }
    word += ch;
    i += 1;
  }
  return { endIndex: command.length, unclosed: true };
}

export function scanShellLexemes(command: string, shellKind: ShellKind): ShellLexResult {
  const substitutions: string[] = [];
  const literals: ShellLiteralSpan[] = [];
  let masked = '';
  let i = 0;
  let parenDepth = 0;
  const caseStack: CaseFrame[] = [];
  let word = '';
  let wordDirty = false;
  let atCommandStart = true;

  const flushWord = () => {
    if (!word) {
      return;
    }
    const cleanWord = wordDirty ? '' : word;
    word = '';
    wordDirty = false;

    if (shellKind !== 'bash' || !cleanWord) {
      atCommandStart = false;
      return;
    }

    const topCase = caseStack[caseStack.length - 1];
    if (topCase && parenDepth === topCase.baseDepth) {
      if (topCase.phase === 'expect_in') {
        if (cleanWord === 'in') {
          topCase.phase = 'pattern';
          atCommandStart = true;
          return;
        }
        atCommandStart = false;
        return;
      }
      if (topCase.phase === 'pattern' && cleanWord === 'esac') {
        caseStack.pop();
        atCommandStart = false;
        return;
      }
      if (topCase.phase === 'body' && atCommandStart && cleanWord === 'esac') {
        caseStack.pop();
        atCommandStart = false;
        return;
      }
    }

    if (atCommandStart && cleanWord === 'case') {
      caseStack.push({ phase: 'expect_in', baseDepth: parenDepth });
      atCommandStart = false;
      return;
    }

    atCommandStart = atCommandStart && COMMAND_PREFIX_KEYWORDS.has(cleanWord);
  };

  while (i < command.length) {
    const ch = command[i];
    if ((shellKind === 'bash' && ch === '\\') || (shellKind === 'pwsh' && ch === '`')) {
      if (i + 1 >= command.length) {
        return { masked, substitutions, hasUnclosed: true, literals };
      }
      wordDirty = true;
      masked += ch + command[i + 1];
      i += 2;
      continue;
    }
    if (shellKind === 'pwsh' && ch === '<' && command[i + 1] === '#') {
      flushWord();
      const bc = scanPwshBlockComment(command, i);
      if (bc.unclosed) {
        return { masked, substitutions, hasUnclosed: true, literals };
      }
      masked += ' ';
      i = bc.endIndex;
      continue;
    }
    if (ch === '#' && (i === 0 || isCommentPredecessor(command[i - 1], shellKind))) {
      flushWord();
      masked += ' ';
      i = skipLineComment(command, i);
      continue;
    }
    if (shellKind === 'bash' && ch === '$' && command[i + 1] === "'") {
      const ansi = scanAnsiCSingleQuoted(command, i);
      if (ansi.unclosed) {
        return { masked, substitutions, hasUnclosed: true, literals };
      }
      literals.push({ maskedIndex: masked.length, raw: command.slice(i, ansi.endIndex) });
      masked += '__STR__';
      wordDirty = true;
      i = ansi.endIndex;
      continue;
    }
    if (ch === "'") {
      const sq = scanSingleQuoted(command, i, shellKind);
      if (sq.unclosed) {
        return { masked, substitutions, hasUnclosed: true, literals };
      }
      literals.push({ maskedIndex: masked.length, raw: command.slice(i, sq.endIndex) });
      masked += '__STR__';
      wordDirty = true;
      i = sq.endIndex;
      continue;
    }
    if (ch === '"') {
      const dq = scanDoubleQuoted(command, i, shellKind, substitutions);
      if (dq.unclosed) {
        return { masked, substitutions, hasUnclosed: true, literals };
      }
      literals.push({ maskedIndex: masked.length, raw: command.slice(i, dq.endIndex) });
      masked += '__STR__';
      wordDirty = true;
      i = dq.endIndex;
      continue;
    }
    if (ch === '$' && command[i + 1] === '(') {
      flushWord();
      const sub = scanDollarParen(command, i, shellKind, substitutions);
      if (sub.unclosed) {
        return { masked, substitutions, hasUnclosed: true, literals };
      }
      masked += '__SUB__';
      wordDirty = true;
      atCommandStart = false;
      i = sub.endIndex;
      continue;
    }
    if (shellKind === 'bash' && ch === '`') {
      flushWord();
      const bt = scanBashBacktick(command, i, substitutions);
      if (bt.unclosed) {
        return { masked, substitutions, hasUnclosed: true, literals };
      }
      masked += '__SUB__';
      wordDirty = true;
      atCommandStart = false;
      i = bt.endIndex;
      continue;
    }

    if (isWordSeparator(ch)) {
      flushWord();
      if (shellKind === 'bash') {
        const topCase = caseStack[caseStack.length - 1];
        if (ch === ';' && topCase && topCase.phase === 'body' && parenDepth === topCase.baseDepth) {
          if (command[i + 1] === ';') {
            topCase.phase = 'pattern';
            atCommandStart = true;
            if (command[i + 2] === '&') {
              masked += ';;&';
              i += 3;
            } else {
              masked += ';;';
              i += 2;
            }
            continue;
          }
          if (command[i + 1] === '&') {
            topCase.phase = 'pattern';
            atCommandStart = true;
            masked += ';&';
            i += 2;
            continue;
          }
        }
        if (ch === '(') {
          if (topCase && topCase.phase === 'pattern' && parenDepth === topCase.baseDepth) {
            masked += ch;
            i += 1;
            continue;
          }
          parenDepth += 1;
          atCommandStart = true;
          masked += ch;
          i += 1;
          continue;
        }
        if (ch === ')') {
          if (topCase && topCase.phase === 'pattern' && parenDepth === topCase.baseDepth) {
            topCase.phase = 'body';
            atCommandStart = true;
            masked += ch;
            i += 1;
            continue;
          }
          if (topCase && parenDepth <= topCase.baseDepth) {
            return { masked, substitutions, hasUnclosed: true, literals };
          }
          if (parenDepth === 0) {
            return { masked, substitutions, hasUnclosed: true, literals };
          }
          parenDepth -= 1;
          atCommandStart = false;
          masked += ch;
          i += 1;
          continue;
        }
        if (ch === ';' || ch === '&' || ch === '|' || ch === '\n' || ch === '\r') {
          atCommandStart = true;
        }
      } else {
        if (ch === '(') {
          parenDepth += 1;
        } else if (ch === ')') {
          if (parenDepth === 0) {
            return { masked, substitutions, hasUnclosed: true, literals };
          }
          parenDepth -= 1;
        }
      }
      masked += ch;
      i += 1;
      continue;
    }

    word += ch;
    masked += ch;
    i += 1;
  }

  flushWord();
  if (parenDepth !== 0 || caseStack.length > 0) {
    return { masked, substitutions, hasUnclosed: true, literals };
  }

  return { masked, substitutions, hasUnclosed: false, literals };
}

export function hasFileRedirection(unquoted: string): boolean {
  const withoutFdDuplication = unquoted.replace(/(?:^|(?<=[\s;|&({]))(?:\d+)?>&[012](?=$|[\s;|&)}])/g, ' ');
  return />/.test(withoutFdDuplication);
}

function getSegmentSeparatorRegex(shellKind: ShellKind): RegExp {
  return shellKind === 'pwsh'
    ? /(?:&&|\|\||(?<![>&<])&(?![>&])|[;|\r\n(){}])+/g
    : /(?:&&|\|\||(?<![>&<])&(?![>&])|[;|\r\n()]|(?:^|(?<=[\s;&|()]))\{(?=$|\s)|(?:^|(?<=[\s;&|()]))\}(?=$|[\s;&|()]))+/g;
}

export function splitSegments(unquoted: string, shellKind: ShellKind): string[] {
  return splitSegmentEntries(unquoted, shellKind).map((entry) => entry.text);
}

export function splitSegmentEntries(
  unquoted: string,
  shellKind: ShellKind,
  literals: readonly ShellLiteralSpan[] = [],
): ShellSegmentEntry[] {
  const separator = getSegmentSeparatorRegex(shellKind);
  const entries: ShellSegmentEntry[] = [];
  let lastIndex = 0;

  const pushSlice = (rawStart: number, rawEnd: number) => {
    const rawSlice = unquoted.slice(rawStart, rawEnd);
    const trimmed = rawSlice.trim();
    if (!trimmed) {
      return;
    }
    const leadingWs = rawSlice.length - rawSlice.trimStart().length;
    const segStart = rawStart + leadingWs;
    const segEnd = segStart + trimmed.length;
    const segLiterals = literals
      .filter((lit) => lit.maskedIndex >= segStart && lit.maskedIndex < segEnd)
      .map((lit) => lit.raw);
    entries.push({ text: trimmed, literals: segLiterals });
  };

  for (const match of unquoted.matchAll(separator)) {
    const matchIndex = match.index ?? 0;
    pushSlice(lastIndex, matchIndex);
    lastIndex = matchIndex + match[0].length;
  }
  pushSlice(lastIndex, unquoted.length);
  return entries;
}

const PRIVILEGE_ESCALATION_HEADS = new Set(['sudo', 'doas', 'su', 'pkexec']);

const BENIGN_ENV_VARS = new Set([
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
  return BENIGN_ENV_VARS.has(name) || /^LC_[A-Z0-9_]+$/.test(name);
}

export function extractCommandTokens(segment: string, shellKind: ShellKind = 'bash'): string[] {
  const tokens = segment.split(/\s+/).filter((token) => token.length > 0);
  let idx = 0;

  while (idx < tokens.length) {
    const tok = tokens[idx];
    const lower = tok.toLowerCase();

    if (tok === '@') {
      idx += 1;
      continue;
    }

    const envMatch = /^([A-Za-z_][A-Za-z0-9_]*)=/.exec(tok);
    if (envMatch) {
      if (shellKind === 'bash' && !isBenignEnvVarName(envMatch[1])) {
        return ['__ENV_EXEC__', ...tokens.slice(idx)];
      }
      idx += 1;
      continue;
    }

    if (shellKind === 'bash' && BASH_CONTROL_FLOW_PREFIXES.has(lower)) {
      idx += 1;
      continue;
    }

    if (PRIVILEGE_ESCALATION_HEADS.has(lower)) {
      return tokens.slice(idx);
    }

    if (lower === 'command' || lower === 'builtin') {
      let next = idx + 1;
      while (next < tokens.length) {
        const arg = tokens[next];
        if (arg === '--') {
          next += 1;
          break;
        }
        if (lower === 'command' && (arg === '-p' || arg === '-v' || arg === '-V')) {
          next += 1;
          continue;
        }
        if (arg.startsWith('-')) {
          return tokens.slice(next);
        }
        break;
      }
      if (next >= tokens.length) {
        return tokens.slice(idx);
      }
      idx = next;
      continue;
    }

    if (lower === 'env') {
      let next = idx + 1;
      let blockedFlag = false;
      while (next < tokens.length) {
        const arg = tokens[next];
        if (arg === '--') {
          next += 1;
          break;
        }
        if (arg === '-i' || arg === '-0' || arg === '--ignore-environment' || arg === '--null') {
          next += 1;
          continue;
        }
        if (arg === '-u' || arg === '--unset' || arg === '-C' || arg === '--chdir') {
          if (next + 1 >= tokens.length) {
            blockedFlag = true;
            break;
          }
          next += 2;
          continue;
        }
        if (arg.startsWith('--unset=') || arg.startsWith('--chdir=')) {
          next += 1;
          continue;
        }
        if (arg === '-S' || arg === '--split-string' || arg.startsWith('--split-string=') || /^-[i0]*S/i.test(arg)) {
          blockedFlag = true;
          break;
        }
        if (/^-[i0]+$/.test(arg)) {
          next += 1;
          continue;
        }
        if (/^-[i0]*[uC]$/.test(arg)) {
          if (next + 1 >= tokens.length) {
            blockedFlag = true;
            break;
          }
          next += 2;
          continue;
        }
        const envAssignMatch = /^([A-Za-z_][A-Za-z0-9_]*)=/.exec(arg);
        if (envAssignMatch) {
          if (!isBenignEnvVarName(envAssignMatch[1])) {
            blockedFlag = true;
            break;
          }
          next += 1;
          continue;
        }
        if (arg.startsWith('-')) {
          blockedFlag = true;
          break;
        }
        break;
      }
      if (blockedFlag) {
        return ['__ENV_SPLIT__', ...tokens.slice(next)];
      }
      if (next >= tokens.length) {
        return tokens.slice(idx);
      }
      idx = next;
      continue;
    }

    if (lower === 'nohup' || lower === 'time') {
      let next = idx + 1;
      while (next < tokens.length) {
        const arg = tokens[next];
        if (arg === '--') {
          next += 1;
          break;
        }
        if (lower === 'time' && arg === '-p') {
          next += 1;
          continue;
        }
        if (arg.startsWith('-')) {
          return tokens.slice(next);
        }
        break;
      }
      if (next >= tokens.length) {
        return tokens.slice(idx);
      }
      idx = next;
      continue;
    }

    if (lower === 'nice') {
      let next = idx + 1;
      let blockedFlag = false;
      while (next < tokens.length) {
        const arg = tokens[next];
        if (arg === '--') {
          next += 1;
          break;
        }
        if (arg === '-n' || arg === '--adjustment') {
          if (next + 1 >= tokens.length) {
            blockedFlag = true;
            break;
          }
          next += 2;
          continue;
        }
        if (/^-n[+-]?\d+$/.test(arg) || /^--adjustment=[+-]?\d+$/.test(arg) || /^-\d+$/.test(arg)) {
          next += 1;
          continue;
        }
        if (arg.startsWith('-')) {
          blockedFlag = true;
          break;
        }
        break;
      }
      if (blockedFlag) {
        return tokens.slice(next);
      }
      if (next >= tokens.length) {
        return tokens.slice(idx);
      }
      idx = next;
      continue;
    }

    if (lower === 'timeout') {
      let next = idx + 1;
      let blockedFlag = false;
      while (next < tokens.length) {
        const arg = tokens[next];
        if (arg === '--') {
          next += 1;
          break;
        }
        if (arg === '-s' || arg === '--signal' || arg === '-k' || arg === '--kill-after') {
          if (next + 1 >= tokens.length) {
            blockedFlag = true;
            break;
          }
          next += 2;
          continue;
        }
        if (
          arg.startsWith('--signal=') ||
          arg.startsWith('--kill-after=') ||
          arg === '--preserve-status' ||
          arg === '--foreground' ||
          arg === '-v' ||
          arg === '--verbose'
        ) {
          next += 1;
          continue;
        }
        if (/^-[sk].+/.test(arg)) {
          next += 1;
          continue;
        }
        if (arg.startsWith('-')) {
          blockedFlag = true;
          break;
        }
        break;
      }
      if (blockedFlag || next >= tokens.length) {
        return tokens.slice(next < tokens.length ? next : idx);
      }
      // Consume the positional <duration> argument of `timeout`
      next += 1;
      if (next >= tokens.length) {
        return tokens.slice(idx);
      }
      idx = next;
      continue;
    }

    break;
  }

  return tokens.slice(idx);
}
