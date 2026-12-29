<script lang="ts">
  import type { TrackStatusItem } from '../types.js';
  import Badge from '../primitives/Badge.svelte';

  export interface TrackStatusBadgeProps {
    track: TrackStatusItem;
    class?: string;
  }

  let { track, class: className = '' }: TrackStatusBadgeProps = $props();

  const variant = $derived.by(() => {
    switch (track.state) {
      case 'healthy':
        return 'success' as const;
      case 'degraded':
        return 'warning' as const;
      case 'open':
        return 'error' as const;
      default:
        return 'neutral' as const;
    }
  });
</script>

<span class={`inline-flex items-center gap-1.5 ${className}`}>
  <Badge {variant} size="sm">
    <span class="size-1.5 rounded-full bg-current"></span>
    <span>{track.state}</span>
  </Badge>
  {#if track.consecutive_failures > 0}
    <span class="font-mono text-[0.6875rem] text-base-500">
      ({track.consecutive_failures} fails)
    </span>
  {/if}
</span>
