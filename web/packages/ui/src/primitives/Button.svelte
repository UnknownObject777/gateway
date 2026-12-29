<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';

  export interface ButtonProps extends HTMLButtonAttributes {
    variant?: 'primary' | 'secondary' | 'ghost' | 'danger';
    size?: 'sm' | 'md';
    loading?: boolean;
    children?: Snippet;
  }

  let {
    variant = 'primary',
    size = 'md',
    loading = false,
    disabled = false,
    type = 'button',
    class: className = '',
    children,
    ...rest
  }: ButtonProps = $props();

  const variantClasses: Record<NonNullable<ButtonProps['variant']>, string> = {
    primary:
      'bg-base-900 text-base-0 border border-transparent hover:bg-base-800 dark:bg-base-0 dark:text-base-1000 dark:hover:bg-base-100',
    secondary:
      'bg-base-0 text-base-900 border border-base-200 hover:bg-base-50 dark:bg-base-900 dark:text-base-0 dark:border-base-850 dark:hover:bg-base-850',
    ghost:
      'bg-transparent text-base-700 border border-transparent hover:bg-base-100/70 dark:text-base-200 dark:hover:bg-base-850/70',
    danger:
      'bg-red-500/15 text-red-700 border border-red-500/30 hover:bg-red-500/25 dark:text-red-200 dark:border-red-500/40'
  };

  const sizeClasses: Record<NonNullable<ButtonProps['size']>, string> = {
    sm: 'h-7 px-2.5 text-[0.8125rem] rounded-lg',
    md: 'h-8 px-3.5 text-[0.8125rem] rounded-xl'
  };
</script>

<button
  {type}
  disabled={disabled || loading}
  aria-busy={loading || undefined}
  class={`inline-flex items-center justify-center gap-1.5 font-medium transition-colors cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed ${variantClasses[variant]} ${sizeClasses[size]} ${className}`}
  {...rest}
>
  {#if loading}
    <span class="shimmer">…</span>
  {/if}
  {#if children}
    {@render children()}
  {/if}
</button>
