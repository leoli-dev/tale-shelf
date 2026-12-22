import { useEffect, type RefObject } from 'react';

// Native details elements handle keyboard toggling but do not dismiss on outside interaction.
export function useDismissDetails(ref: RefObject<HTMLDetailsElement | null>) {
  useEffect(() => {
    function dismiss(event: Event) {
      const menu = ref.current;
      if (menu?.open && event.target instanceof Node && !menu.contains(event.target)) {
        menu.open = false;
      }
    }

    document.addEventListener('pointerdown', dismiss);
    document.addEventListener('focusin', dismiss);
    return () => {
      document.removeEventListener('pointerdown', dismiss);
      document.removeEventListener('focusin', dismiss);
    };
  }, [ref]);
}
