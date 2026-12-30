<script lang="ts">
  import type { TrackHealthState, TrackStatusItem } from '../types.js';
  import { mergeLabels } from '../internal/merge-labels.js';
  import {
    DEFAULT_TRACK_STATUS_BADGE_LABELS,
    type TrackStatusBadgeLabels
  } from '../labels.js';
  import Badge from '../primitives/Badge.svelte';

  export interface TrackStatusBadgeProps {
    track: TrackStatusItem;
    labels?: Partial<TrackStatusBadgeLabels>;
    class?: string;
  }

  let { track, labels, class: className = '' }: TrackStatusBadgeProps = $props();

  const mergedLabels = $derived(
    mergeLabels(DEFAULT_TRACK_STATUS_BADGE_LABELS, labels)
  );

  const stateLabel = $derived(
    mergedLabels.stateLabels?.[track.state as TrackHealthState] ?? track.state
  );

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
    <span>{stateLabel}</span>
  </Badge>
  {#if track.consecutive_failures > 0}
    <span class="font-mono text-[0.6875rem] text-base-500">
      {mergedLabels.formatFailures(track.consecutive_failures)}
    </span>
  {/if}
</span>
