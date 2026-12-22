import type { Preferences } from './preferences-store';

export const backgrounds = {
  theme: '跟随主题', white: '纯白', ivory: '米白', yellow: '浅黄', blue: '浅蓝', green: '浅绿',
} satisfies Record<Preferences['reader_background'], string>;

const tones = {
  theme: ['跟随主题', '跟随主题'],
  ink: ['墨灰', '浅灰'],
  brown: ['深棕', '暖杏'],
  slate: ['蓝灰', '雾蓝'],
} satisfies Record<Preferences['reader_text'], string[]>;

export function paper(prefs: Preferences, darkMode: boolean) {
  const fixed = prefs.reader_background !== 'theme';
  const dark = !fixed && darkMode;
  function background(value: Preferences['reader_background']) {
    return value === 'theme' ? 'var(--ground)' : `var(--paper-${value})`;
  }
  function text(value: Preferences['reader_text']) {
    if (value === 'theme') return fixed ? 'var(--reading-light)' : 'var(--reading)';
    return `var(--tone-${value}${dark ? '-light' : ''})`;
  }
  return {
    background, text, dark,
    labels: Object.entries(tones).map(([value, names]) => ({
      value: value as Preferences['reader_text'], label: names[dark ? 1 : 0],
    })),
    variables: {
      '--paper': background(prefs.reader_background),
      '--paper-text': text(prefs.reader_text),
    },
  };
}
