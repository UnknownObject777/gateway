<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';

  export interface IconButtonProps extends HTMLButtonAttributes {
    label: string;
    variant?: 'ghost' | 'secondary' | 'primary';
    size?: 'sm' | 'md';
    hoverReveal?: boolean;
    children?: Snippet;
  }

  let {
    label,
    variant = 'ghost',
    size = 'md',
    hoverReveal = false,
    type = 'button',
    class: className = '',
    children,
    ...rest
  }: IconButtonProps = $props();

  const variantClasses = {
    ghost:
      'bg-transparent text-base-600 hover:text-base-900 hover:bg-base-100/70 dark:text-base-400 dark:hover:text-base-0 dark:hover:bg-base-800/60',
    secondary:
      'bg-base-0 text-base-800 border border-base-200 hover:bg-base-50 dark:bg-base-900 dark:text-base-100 dark:border-base-850 dark:hover:bg-base-850',
    primary:
      'bg-base-900 text-base-0 hover:bg-base-800 dark:bg-base-0 dark:text-base-1000 dark:hover:bg-base-100'
  };

  const sizeClasses = {
    sm: 'size-7 rounded-lg',
    md: 'size-8 rounded-xl'
  };
</script>

<button
  {type}
  aria-label={label}
  title={label}
  class={`inline-flex items-center justify-center transition-colors cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed ${variantClasses[variant]} ${sizeClasses[size]} ${hoverReveal ? 'hover-reveal' : ''} ${className}`}
  {...rest}
>
  {#if children}
    {@render children()}
  {/if}
</button>
