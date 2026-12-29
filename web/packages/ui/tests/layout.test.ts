import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import {
  AppSidebarShell,
  Collapsible,
  ConfirmDialog,
  Drawer,
  DropdownMenu,
  FloatingShell,
  Modal,
  ResizableSidePanel,
  Toaster,
  createToastController
} from '../src/layout/index.js';

function textSnippet(text: string) {
  return createRawSnippet(() => ({
    render: () => `<div>${text}</div>`
  }));
}

describe('@gateway/ui layout & A11y overlays', () => {
  it('traps focus in Modal, closes on Escape, and restores focus to previous element', async () => {
    const opener = document.createElement('button');
    opener.textContent = 'Open Modal';
    document.body.appendChild(opener);
    opener.focus();

    const onClose = vi.fn();
    const { rerender } = render(Modal, {
      props: {
        open: true,
        title: 'Create Card',
        onclose: onClose,
        children: createRawSnippet(() => ({
          render: () =>
            '<div><input placeholder="Title" /><button type="button">Submit</button></div>'
        }))
      }
    });

    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveAttribute('aria-modal', 'true');

    await waitFor(() => {
      expect(dialog.contains(document.activeElement)).toBe(true);
    });

    const submitBtn = screen.getByRole('button', { name: 'Submit' });
    submitBtn.focus();
    await fireEvent.keyDown(dialog, { key: 'Tab' });
    expect(dialog.contains(document.activeElement)).toBe(true);

    await fireEvent.keyDown(document, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);

    await rerender({ open: false, title: 'Create Card', onclose: onClose });
    expect(document.activeElement).toBe(opener);
    opener.remove();
  });

  it('closes Drawer on Escape and supports ConfirmDialog actions', async () => {
    const onDrawerClose = vi.fn();
    render(Drawer, {
      props: {
        open: true,
        title: 'Log Drawer',
        onclose: onDrawerClose,
        children: textSnippet('Drawer Body')
      }
    });
    expect(screen.getByRole('dialog', { name: 'Log Drawer' })).toBeInTheDocument();
    await fireEvent.keyDown(document, { key: 'Escape' });
    expect(onDrawerClose).toHaveBeenCalledTimes(1);

    const onConfirm = vi.fn();
    const onCancel = vi.fn();
    render(ConfirmDialog, {
      props: {
        open: true,
        title: 'Approve Card',
        message: 'Move card to Done?',
        confirmLabel: 'Approve',
        onconfirm: onConfirm,
        oncancel: onCancel
      }
    });
    await fireEvent.click(screen.getByRole('button', { name: 'Approve' }));
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });

  it('supports keyboard navigation in DropdownMenu', async () => {
    const onSelect = vi.fn();
    render(DropdownMenu, {
      props: {
        label: 'Theme',
        items: [
          { id: 'light', label: 'Light' },
          { id: 'dark', label: 'Dark' },
          { id: 'oled-dark', label: 'OLED Dark' }
        ],
        onselect: onSelect
      }
    });

    const trigger = screen.getByRole('button', { name: /Theme/ });
    await fireEvent.click(trigger);

    const menu = screen.getByRole('menu');
    const items = screen.getAllByRole('menuitem');
    expect(items).toHaveLength(3);

    await fireEvent.keyDown(menu, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(items[1]);

    await fireEvent.click(items[1]!);
    expect(onSelect).toHaveBeenCalledWith(expect.objectContaining({ id: 'dark' }));
  });

  it('restores focus to trigger element when DropdownMenu is closed with Escape', async () => {
    render(DropdownMenu, {
      props: {
        label: 'Actions',
        items: [
          { id: 'one', label: 'One' },
          { id: 'two', label: 'Two' }
        ]
      }
    });

    const trigger = screen.getByRole('button', { name: /Actions/ });
    trigger.focus();
    await fireEvent.click(trigger);

    const menu = screen.getByRole('menu');
    await waitFor(() => {
      expect(menu.contains(document.activeElement)).toBe(true);
    });

    await fireEvent.keyDown(menu, { key: 'Escape' });
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    expect(document.activeElement).toBe(trigger);
  });

  it('toggles Collapsible aria-expanded and resizes ResizableSidePanel with Arrow keys', async () => {
    render(Collapsible, {
      props: { title: 'Advanced options', children: textSnippet('Hidden content') }
    });
    const toggle = screen.getByRole('button', { name: /Advanced options/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('Hidden content')).toBeInTheDocument();

    render(ResizableSidePanel, {
      props: { width: 300, minWidth: 200, maxWidth: 500, children: textSnippet('Main') }
    });
    const sep = screen.getByRole('separator', { name: 'Resize side panel' });
    await fireEvent.keyDown(sep, { key: 'ArrowLeft' });
    expect(sep).toHaveAttribute('aria-valuenow', '316');
  });

  it('renders AppSidebarShell, FloatingShell, and Toaster notifications', async () => {
    render(AppSidebarShell, {
      props: {
        title: 'Gateway Console',
        children: textSnippet('Workspace')
      }
    });
    const collapseBtn = screen.getByRole('button', { name: 'Collapse sidebar' });
    await fireEvent.click(collapseBtn);
    expect(screen.getByRole('button', { name: 'Expand sidebar' })).toBeInTheDocument();

    render(FloatingShell, { props: { children: textSnippet('Composer') } });
    expect(screen.getByText('Composer')).toBeInTheDocument();

    const ctrl = createToastController();
    let list: ReturnType<typeof Array.from> = [];
    const unsub = ctrl.subscribe((items) => {
      list = items;
    });
    const id = ctrl.push({ title: 'Card moved to Done', variant: 'success', durationMs: 0 });
    expect(list).toHaveLength(1);
    render(Toaster, {
      props: {
        toasts: list as never[],
        ondismiss: (toastId) => ctrl.dismiss(toastId)
      }
    });
    expect(screen.getByRole('status')).toHaveTextContent('Card moved to Done');
    ctrl.dismiss(id);
    expect(list).toHaveLength(0);
    unsub();
  });
});
