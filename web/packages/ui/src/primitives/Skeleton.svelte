<script lang="ts">
  export interface SkeletonProps {
    width?: string;
    height?: string;
    rounded?: 'md' | 'lg' | '2xl' | 'full';
    class?: string;
  }

  let {
    width = '100%',
    height = '1rem',
    rounded = 'lg',
    class: className = ''
  }: SkeletonProps = $props();

  const radiusClasses = {
    md: 'rounded-md',
    lg: 'rounded-lg',
    '2xl': 'rounded-2xl',
    full: 'rounded-full'
  };
</script>

<div
  aria-hidden="true"
  style={`width: ${width}; height: ${height};`}
  class={`animate-pulse bg-base-100 dark:bg-base-850 ${radiusClasses[rounded]} ${className}`}
></div>
