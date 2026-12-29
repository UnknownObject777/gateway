import '@testing-library/jest-dom/vitest';

if (typeof Element !== 'undefined' && typeof Element.prototype.animate !== 'function') {
  Element.prototype.animate = function animate() {
    const anim = {
      onfinish: null as ((ev: AnimationPlaybackEvent) => unknown) | null,
      oncancel: null as ((ev: AnimationPlaybackEvent) => unknown) | null,
      cancel: () => {},
      finish: () => {
        if (typeof anim.onfinish === 'function') {
          anim.onfinish(new Event('finish') as AnimationPlaybackEvent);
        }
      },
      play: () => {},
      pause: () => {},
      reverse: () => {}
    };
    queueMicrotask(() => {
      if (typeof anim.onfinish === 'function') {
        anim.onfinish(new Event('finish') as AnimationPlaybackEvent);
      }
    });
    return anim as unknown as Animation;
  };
}
