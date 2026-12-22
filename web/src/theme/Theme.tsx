const system = window.matchMedia('(prefers-color-scheme: dark)');
function apply() {
  const root = document.documentElement.dataset;
  const preferred = root.preferenceTheme;
  const next = preferred === 'light' || preferred === 'dark' ? preferred : system.matches ? 'dark' : 'light';
  if (root.theme === next) return;
  root.theme = next;
  window.dispatchEvent(new Event('taleshelf:theme-applied'));
}
apply();
system.addEventListener('change', apply);
window.addEventListener('taleshelf:theme', apply);
export {};
