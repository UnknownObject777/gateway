import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import {
  Badge,
  Button,
  Checkbox,
  IconButton,
  Input,
  KeyPill,
  Select,
  SensitiveInput,
  Skeleton,
  Switch,
  Textarea,
  Tooltip
} from '../src/primitives/index.js';

function textSnippet(text: string) {
  return createRawSnippet(() => ({
    render: () => `<span>${text}</span>`
  }));
}

describe('@gateway/ui primitives', () => {
  it('renders Button with loading aria-busy and click handler', async () => {
    const onClick = vi.fn();
    const { rerender } = render(Button, {
      props: { onclick: onClick, children: textSnippet('Save') }
    });

    const btn = screen.getByRole('button', { name: 'Save' });
    await fireEvent.click(btn);
    expect(onClick).toHaveBeenCalledTimes(1);

    await rerender({ loading: true, children: textSnippet('Save') });
    expect(btn).toHaveAttribute('aria-busy', 'true');
    expect(btn).toBeDisabled();
  });

  it('renders IconButton with accessible label', async () => {
    const onClick = vi.fn();
    render(IconButton, {
      props: { label: 'Refresh tracks', onclick: onClick, children: textSnippet('↻') }
    });
    const btn = screen.getByRole('button', { name: 'Refresh tracks' });
    await fireEvent.click(btn);
    expect(onClick).toHaveBeenCalledTimes(1);
  });

  it('toggles Switch aria-checked and fires onchange', async () => {
    const onChange = vi.fn();
    render(Switch, {
      props: { checked: false, label: 'Show Done Column', onchange: onChange }
    });
    const sw = screen.getByRole('switch', { name: 'Show Done Column' });
    expect(sw).toHaveAttribute('aria-checked', 'false');
    await fireEvent.click(sw);
    expect(sw).toHaveAttribute('aria-checked', 'true');
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it('toggles Checkbox', async () => {
    const onChange = vi.fn();
    render(Checkbox, { props: { checked: false, label: 'Allow freeform', onchange: onChange } });
    const cb = screen.getByRole('checkbox', { name: 'Allow freeform' });
    await fireEvent.click(cb);
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it('masks plain secret in SensitiveInput and highlights vault:// references', async () => {
    const { rerender } = render(SensitiveInput, {
      props: { value: 'dummy-secret-token', ariaLabel: 'API Token' }
    });
    const input = screen.getByLabelText('API Token') as HTMLInputElement;
    expect(input.type).toBe('password');

    const toggleBtn = screen.getByRole('button', { name: 'Show secret' });
    await fireEvent.click(toggleBtn);
    expect(input.type).toBe('text');
    expect(screen.getByRole('button', { name: 'Hide secret' })).toHaveAttribute(
      'aria-pressed',
      'true'
    );

    await rerender({ value: 'vault://nvidia-nim-key', ariaLabel: 'API Token' });
    expect(input.type).toBe('text');
    expect(screen.getByTestId('vault-ref-badge')).toHaveTextContent('vault://');
  });

  it('renders Select, Input, Textarea, Badge, KeyPill, Tooltip, and Skeleton', async () => {
    const onSelect = vi.fn();
    render(Select, {
      props: {
        value: 'refactor',
        ariaLabel: 'Workflow Scene',
        options: [
          { value: 'ask', label: 'Ask' },
          { value: 'refactor', label: 'Refactor' }
        ],
        onchange: onSelect
      }
    });
    const select = screen.getByLabelText('Workflow Scene') as HTMLSelectElement;
    await fireEvent.change(select, { target: { value: 'ask' } });
    expect(onSelect).toHaveBeenCalledWith('ask');

    render(Input, { props: { value: 'hello', placeholder: 'Card title' } });
    expect(screen.getByPlaceholderText('Card title')).toHaveValue('hello');

    render(Textarea, { props: { value: 'details', placeholder: 'Description' } });
    expect(screen.getByPlaceholderText('Description')).toHaveValue('details');

    render(Badge, { props: { variant: 'success', children: textSnippet('healthy') } });
    expect(screen.getByText('healthy')).toBeInTheDocument();

    render(KeyPill, { props: { children: textSnippet('Esc') } });
    expect(screen.getByText('Esc')).toBeInTheDocument();

    render(Tooltip, {
      props: { text: 'Copy blob ID', children: textSnippet('Hover me') }
    });
    const trigger = screen.getByText('Hover me');
    await fireEvent.mouseEnter(trigger.parentElement!.parentElement!);
    expect(screen.getByRole('tooltip')).toHaveTextContent('Copy blob ID');

    const { container } = render(Skeleton, { props: { width: '120px', height: '16px' } });
    expect(container.querySelector('[aria-hidden="true"]')).toBeInTheDocument();
  });
});
