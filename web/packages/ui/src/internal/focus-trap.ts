import { pushEscapeHandler } from './escape-stack.js';

const FOCUSABLE_SELECTOR = [
  'a[href]',
  'button:not([disabled])',
  'input:not([disabled]):not([type="hidden"])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  '[tabindex]:not([tabindex="-1"])'
].join(', ');

export function getFocusableElements(container: HTMLElement): HTMLElement[] {
  const candidates = Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR));
  return candidates.filter((el) => {
    if (el.hasAttribute('disabled')) return false;
    if (el.getAttribute('aria-hidden') === 'true') return false;
    return true;
  });
}

export interface FocusTrapOptions {
  active?: boolean;
  onEscape?: () => void;
  restoreFocus?: boolean;
  initialFocusSelector?: string;
}

export function trapFocus(node: HTMLElement, options: FocusTrapOptions = {}) {
  let currentOptions = { active: true, restoreFocus: true, ...options };
  let previousActive: HTMLElement | null = null;
  let popEscape: (() => void) | null = null;

  function focusInitial(): void {
    if (typeof document === 'undefined') return;
    if (currentOptions.initialFocusSelector) {
      const explicit = node.querySelector<HTMLElement>(currentOptions.initialFocusSelector);
      if (explicit) {
        explicit.focus();
        return;
      }
    }
    const autofocusEl = node.querySelector<HTMLElement>('[autofocus]');
    if (autofocusEl) {
      autofocusEl.focus();
      return;
    }
    const focusables = getFocusableElements(node);
    if (focusables.length > 0 && focusables[0]) {
      focusables[0].focus();
      return;
    }
    if (!node.hasAttribute('tabindex')) {
      node.setAttribute('tabindex', '-1');
    }
    node.focus();
  }

  function handleKeyDown(event: KeyboardEvent): void {
    if (!currentOptions.active || event.key !== 'Tab') return;

    const focusables = getFocusableElements(node);
    if (focusables.length === 0) {
      event.preventDefault();
      node.focus();
      return;
    }

    const first = focusables[0]!;
    const last = focusables[focusables.length - 1]!;
    const active = document.activeElement as HTMLElement | null;

    if (event.shiftKey) {
      if (!active || active === first || !node.contains(active)) {
        event.preventDefault();
        last.focus();
      }
    } else if (!active || active === last || !node.contains(active)) {
      event.preventDefault();
      first.focus();
    }
  }

  function activate(): void {
    if (typeof document === 'undefined') return;
    previousActive = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    node.addEventListener('keydown', handleKeyDown);
    if (currentOptions.onEscape) {
      popEscape = pushEscapeHandler(currentOptions.onEscape);
    }
    queueMicrotask(() => {
      if (currentOptions.active && node.isConnected) {
        focusInitial();
      }
    });
  }

  function deactivate(): void {
    node.removeEventListener('keydown', handleKeyDown);
    if (popEscape) {
      popEscape();
      popEscape = null;
    }
    if (currentOptions.restoreFocus && previousActive && previousActive.isConnected) {
      previousActive.focus();
    }
    previousActive = null;
  }

  if (currentOptions.active) {
    activate();
  }

  return {
    update(nextOptions: FocusTrapOptions = {}) {
      const wasActive = currentOptions.active;
      currentOptions = { active: true, restoreFocus: true, ...nextOptions };
      if (!wasActive && currentOptions.active) {
        activate();
      } else if (wasActive && !currentOptions.active) {
        deactivate();
      }
    },
    destroy() {
      deactivate();
    }
  };
}

export function attachFocusTrap(options: FocusTrapOptions = {}) {
  return (node: HTMLElement) => {
    const handle = trapFocus(node, options);
    return () => handle.destroy();
  };
}
