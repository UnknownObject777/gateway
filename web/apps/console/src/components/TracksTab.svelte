<script lang="ts">
  import type { TrackStatusItem } from '@gateway/ui';
  import { TrackStatusBadge } from '@gateway/ui/agentic';
  import type { HealthzResponse } from '../lib/api.js';

  interface Props {
    tracks: TrackStatusItem[];
    healthz: HealthzResponse | null;
    healthError: string | null;
  }

  let { tracks, healthz, healthError }: Props = $props();
</script>

<section class="space-y-4">
  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
    <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 mb-3">
      Compute Tracks &amp; Circuit Breakers
    </h2>
    <div class="overflow-x-auto">
      <table class="w-full border-collapse text-[0.8125rem]">
        <thead>
          <tr class="border-b border-base-100 text-left text-[0.75rem] text-base-500 dark:border-base-850">
            <th class="py-2 pr-3 font-medium">Track ID</th>
            <th class="py-2 pr-3 font-medium">Circuit</th>
            <th class="py-2 pr-3 font-medium">Configured</th>
            <th class="py-2 pr-3 font-medium">Requests (Total / Failed)</th>
            <th class="py-2 font-medium">Last Error</th>
          </tr>
        </thead>
        <tbody>
          {#if tracks.length === 0}
            <tr>
              <td colspan="5" class="py-4 text-base-500">No compute tracks registered.</td>
            </tr>
          {:else}
            {#each tracks as track (track.track_id)}
              <tr class="border-b border-base-100/70 dark:border-base-850/70">
                <td class="py-2 pr-3 font-mono">{track.track_id}</td>
                <td class="py-2 pr-3"><TrackStatusBadge {track} /></td>
                <td class="py-2 pr-3">{track.configured ? 'yes' : 'no'}</td>
                <td class="py-2 pr-3 font-mono">
                  {track.total_requests} / {track.failed_requests}
                </td>
                <td class="py-2 font-mono text-base-500">
                  {track.last_error_code ?? '—'}
                </td>
              </tr>
            {/each}
          {/if}
        </tbody>
      </table>
    </div>
  </div>

  <div class="rounded-2xl border border-base-100 bg-base-0 p-4 dark:border-base-850 dark:bg-base-900">
    <h2 class="text-[0.9375rem] font-medium text-base-950 dark:text-base-0 m-0 mb-2">
      Live /healthz Payload
    </h2>
    <pre class="m-0 max-h-72 overflow-auto rounded-xl border border-base-100 bg-base-50 p-3 font-mono text-[0.75rem] dark:border-base-850 dark:bg-base-950">{healthz ? JSON.stringify(healthz, null, 2) : (healthError ?? 'Loading…')}</pre>
  </div>
</section>
