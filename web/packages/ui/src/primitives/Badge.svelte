<script lang="ts">
  import type { Snippet } from 'svelte';

  export interface BadgeProps {
    variant?: 'neutral' | 'info' | 'success' | 'warning' | 'error';
    size?: 'sm' | 'md';
    pill?: boolean;
    class?: string;
    children?: Snippet;
  }

  let {
    variant = 'neutral',
    size = 'sm',
    pill = true,
    class: className = '',
    children
  }: BadgeProps = $props();

  const variantClasses: Record<NonNullable<BadgeProps['variant']>, string> = {
    neutral:
      'bg-base-100 text-base-700 border-base-200 dark:bg-base-850 dark:text-base-200 dark:border-base-800',
    info:
      'bg-blue-500/20 text-blue-700 border-transparent dark:text-blue-200',
    success:
      'bg-green-500/20 text-green-700 border-transparent dark:text-green-200',
    warning:
      'bg-amber-500/20 text-amber-800 border-transparent dark:text-amber-200',
    error:
      'bg-red-500/20 text-red-700 border-transparent dark:text-red-200'
  };

  const sizeClasses = {
    sm: 'text-[0.6875rem] px-2 py-0.5',
    md: 'text-[0.75rem] px-2.5 py-0.5'
  };
</script>

<span
  class={`inline-flex items-center gap-1 font-medium border leading-tight ${
    pill ? 'rounded-full' : 'rounded-lg uppercase tracking-wide'
  } ${variantClasses[variant]} ${sizeClasses[size]} ${className}`}
>
  {#if children}
    {@render children()}
  {/if}
</span>
