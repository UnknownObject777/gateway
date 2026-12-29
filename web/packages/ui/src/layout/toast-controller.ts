import type { ToastMessage } from '../types.js';

export interface ToastInput {
  title: string;
  description?: string;
  variant?: ToastMessage['variant'];
  durationMs?: number;
}

export class ToastController {
  private listeners = new Set<(items: ToastMessage[]) => void>();
  private items: ToastMessage[] = [];
  private seq = 0;

  subscribe(fn: (items: ToastMessage[]) => void): () => void {
    this.listeners.add(fn);
    fn(this.items);
    return () => {
      this.listeners.delete(fn);
    };
  }

  push(input: ToastInput): string {
    const id = `toast-${++this.seq}`;
    const toast: ToastMessage = {
      id,
      title: input.title,
      description: input.description,
      variant: input.variant ?? 'neutral',
      durationMs: input.durationMs ?? 4000
    };
    this.items = [...this.items, toast];
    this.emit();
    if (toast.durationMs && toast.durationMs > 0 && typeof setTimeout !== 'undefined') {
      setTimeout(() => this.dismiss(id), toast.durationMs);
    }
    return id;
  }

  dismiss(id: string): void {
    const next = this.items.filter((t) => t.id !== id);
    if (next.length !== this.items.length) {
      this.items = next;
      this.emit();
    }
  }

  clear(): void {
    this.items = [];
    this.emit();
  }

  private emit(): void {
    for (const fn of this.listeners) {
      fn(this.items);
    }
  }
}

export function createToastController(): ToastController {
  return new ToastController();
}
