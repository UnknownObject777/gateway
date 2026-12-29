import { cubicOut, quintOut } from 'svelte/easing';
import type { TransitionConfig } from 'svelte/transition';

export interface FlyAndScaleParams {
  y?: number;
  x?: number;
  start?: number;
  duration?: number;
}

export function flyAndScale(
  node: Element,
  params: FlyAndScaleParams = {}
): TransitionConfig {
  const style = getComputedStyle(node);
  const transform = style.transform === 'none' ? '' : style.transform;
  const y = params.y ?? -8;
  const x = params.x ?? 0;
  const start = params.start ?? 0.95;
  const duration = params.duration ?? 200;

  return {
    duration,
    delay: 0,
    easing: cubicOut,
    css: (t) => {
      const ty = (1 - t) * y;
      const tx = (1 - t) * x;
      const s = start + (1 - start) * t;
      return `transform: ${transform} translate3d(${tx}px, ${ty}px, 0) scale(${s}); opacity: ${t};`;
    }
  };
}

export interface SlideRevealParams {
  duration?: number;
}

export function slideReveal(
  node: Element,
  params: SlideRevealParams = {}
): TransitionConfig {
  const style = getComputedStyle(node);
  const opacity = +style.opacity;
  const height = parseFloat(style.height) || 0;
  const duration = params.duration ?? 300;

  return {
    duration,
    delay: 0,
    easing: quintOut,
    css: (t) => `overflow: hidden; opacity: ${t * opacity}; max-height: ${t * height}px;`
  };
}
