export function handleMenuKeyDown(
  event: KeyboardEvent,
  items: HTMLElement[],
  currentIndex: number,
  onFocusIndex: (index: number) => void,
  onClose?: () => void
): number {
  if (items.length === 0) return -1;

  let next = currentIndex;
  switch (event.key) {
    case 'ArrowDown':
      event.preventDefault();
      next = currentIndex < 0 ? 0 : (currentIndex + 1) % items.length;
      break;
    case 'ArrowUp':
      event.preventDefault();
      next = currentIndex <= 0 ? items.length - 1 : currentIndex - 1;
      break;
    case 'Home':
      event.preventDefault();
      next = 0;
      break;
    case 'End':
      event.preventDefault();
      next = items.length - 1;
      break;
    case 'Escape':
      event.preventDefault();
      onClose?.();
      return currentIndex;
    case 'Tab':
      onClose?.();
      return currentIndex;
    default:
      return currentIndex;
  }

  const target = items[next];
  if (target) {
    target.focus();
    onFocusIndex(next);
  }
  return next;
}
