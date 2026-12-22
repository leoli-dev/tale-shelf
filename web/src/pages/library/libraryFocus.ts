import { recoverHiddenFocus } from '../../ui/hiddenControlFocus';

export function recoverLibraryFocus(shelf: HTMLElement | null, toolbar: HTMLElement | null) {
  recoverHiddenFocus(toolbar, () => '#library-search, .library-search-trigger');
  recoverHiddenFocus(shelf, active => {
    if (active.closest('.view-switch')) return '.view-switch [aria-pressed="false"]';
    if (active.closest('.mobile-sort')) return '.library-list-heading input:checked';
    if (active.closest('.ts-segmented')) return '.mobile-sort select';
    if (active.closest('.resume-slot')) return '.library-list-heading h2, .library-empty h1';
    return null;
  });
}
