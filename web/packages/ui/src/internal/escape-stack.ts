export interface EscapeEntry {
  id: symbol;
  onEscape: () => void;
}

const stack: EscapeEntry[] = [];
let listenerAttached = false;

function handleGlobalKeyDown(event: KeyboardEvent): void {
  if (event.key !== 'Escape' || stack.length === 0) return;
  const top = stack[stack.length - 1];
  if (!top) return;
  event.preventDefault();
  event.stopPropagation();
  top.onEscape();
}

function ensureListener(): void {
  if (listenerAttached || typeof document === 'undefined') return;
  document.addEventListener('keydown', handleGlobalKeyDown, true);
  listenerAttached = true;
}

function cleanupListenerIfEmpty(): void {
  if (!listenerAttached || stack.length > 0 || typeof document === 'undefined') return;
  document.removeEventListener('keydown', handleGlobalKeyDown, true);
  listenerAttached = false;
}

export function pushEscapeHandler(onEscape: () => void): () => void {
  const id = Symbol('escape-overlay');
  stack.push({ id, onEscape });
  ensureListener();

  return () => {
    const idx = stack.findIndex((entry) => entry.id === id);
    if (idx !== -1) {
      stack.splice(idx, 1);
    }
    cleanupListenerIfEmpty();
  };
}

export function isTopEscapeHandler(id: symbol): boolean {
  const top = stack[stack.length - 1];
  return top?.id === id;
}

export function getEscapeStackDepth(): number {
  return stack.length;
}
