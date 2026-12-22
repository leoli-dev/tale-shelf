const paths = {
  download: "M12 3v12m-5-5 5 5 5-5M4 15v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4",
  bell: "M5 16h14l-2-3V9a5 5 0 0 0-10 0v4z M10 19a2 2 0 0 0 4 0 M12 2v2",
  grid: 'M4 4h6v6H4z M14 4h6v6h-6z M4 14h6v6H4z M14 14h6v6h-6z',
  rows: 'M4 6h2m4 0h10M4 12h2m4 0h10M4 18h2m4 0h10',

  grip: "M9 6h.1 M15 6h.1 M9 12h.1 M15 12h.1 M9 18h.1 M15 18h.1",
  edit: "M4 20h4L19 9l-4-4L4 16z M14 6l4 4",
  history: "M3 12a9 9 0 1 0 3-6.7 M3 4v5h5 M12 8v4l3 2",
  wave: "M3 12h2 M7 8v8 M11 5v14 M15 9v6 M19 11v2",
  speaker: "M4 9h4l5-4v14l-5-4H4z M17 9a4 4 0 0 1 0 6",
  cloud: "M7 18h10a4 4 0 0 0 .5-8A6 6 0 0 0 6 9.5 4.3 4.3 0 0 0 7 18z",
  server: "M4 4h16v6H4z M4 14h16v6H4z M8 7h.1 M8 17h.1",
  refresh: "M20 11a8 8 0 1 0-2.3 5.7 M20 5v6h-6",
  library: 'M4 4h4v16H4z M11 4h3v16h-3z M16 6l3-1 4 14-3 1z',
  book: 'M12 6c-3-2-6-2-10-1v14c4-1 7-1 10 1 3-2 6-2 10-1V5c-4-1-7-1-10 1z M12 6v14',
  jobs: 'M3 10v4 M7 6v12 M12 3v18 M17 8v8 M21 10v4',
  bookmark: 'M6 4h12v17l-6-4-6 4z',
  bookmarkPlus: 'M6 4h12v17l-6-4-6 4z M9 10h6 M12 7v6',
  trash: 'M4 7h16 M9 7V4h6v3 M6 7l1 13h10l1-13 M10 10v7 M14 10v7',
  settings: 'M4 7h5m5 0h6 M4 17h9m5 0h2 M9 4v6h5V4z M13 14v6h5v-6z',
  overview: 'M3 4h7v7H3z M14 4h7v4h-7z M14 12h7v8h-7z M3 15h7v5H3z',
  user: 'M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0z M4 21v-2a8 6 0 0 1 16 0v2',
  controls: 'M4 6h16 M4 12h16 M4 18h16',
  folder: 'M3 7V5h6l2 2h10v13H3z M12 17v-6m-3 3 3-3 3 3',
  plus: 'M12 5v14 M5 12h14',
  search: 'M16 10a6 6 0 1 1-12 0 6 6 0 0 1 12 0z M15 15l5 5',
  arrow: 'M4 12h15m-6-6 6 6-6 6',
  back: 'M20 12H5m6-6-6 6 6 6',
  close: 'M6 6l12 12 M18 6 6 18',
  more: 'M5 12h.1 M12 12h.1 M19 12h.1',
  exit: 'M11 4H4v16h7 M10 12h11m-5-5 5 5-5 5',
  headphones: 'M4 15v-3a8 8 0 0 1 16 0v3 M4 13h4v7H5a1 1 0 0 1-1-1z M20 13h-4v7h3a1 1 0 0 0 1-1z',
  list: 'M8 6h13 M8 12h13 M8 18h13 M3 6h.1 M3 12h.1 M3 18h.1',
  play: 'M7 4l13 8-13 8z',
  pause: 'M8 5v14 M16 5v14',
  clock: 'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0z M12 6v6l4 2',
  collapse: 'M5.25 9l6.75 6.75L18.75 9',
  chevron: 'M8 10l4 4 4-4',
  rewind15: 'M4 4v5h5 M4 9a9 9 0 1 1-1 6 M8 12l2-1v6 M16 11h-3v3h2a1.5 1.5 0 1 1-2 2',
  forward15: 'M20 4v5h-5 M20 9a9 9 0 1 0 1 6 M8 12l2-1v6 M16 11h-3v3h2a1.5 1.5 0 1 1-2 2',
  sleep: 'M20 15A9 9 0 0 1 9 4a9 9 0 1 0 11 11z',
  continuous: 'M3 7h15l-3-3 M21 17H6l3 3 M18 7l-3 3 M6 17l3-3',
  panelOpen: 'M3 4h18v16H3z M15 4v16 M11 9l-3 3 3 3',
  panelClose: 'M3 4h18v16H3z M15 4v16 M8 9l3 3-3 3',
  check: 'M4 12l5 5L20 6',
  warning: 'M12 3l10 18H2z M12 9v5 M12 17v.1',
  previous: 'M5 5v14 M19 5L8 12l11 7z',
  next: 'M19 5v14 M5 5l11 7-11 7z',
  sort: 'M4 6h13 M4 11h9 M4 16h5 M18 10v10m-3-3 3 3 3-3',
  captionsCheck: 'M4 5h16v14H4z M7 9.5h5 M7 13.5h3 M11.5 12.5l2 2 4-4',
} as const;

export type IconName = keyof typeof paths;

export function Icon({ name }: { name: IconName }) {
  return <svg className="ui-icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false"
    fill={name === 'play' ? 'currentColor' : 'none'} stroke="currentColor"
    strokeWidth={name === 'collapse' ? 2.55 : name === 'more' || name === 'grip' ? 3.5 : 1.65} strokeLinecap="round" strokeLinejoin="round">
    <path d={paths[name]} />
  </svg>;
}

export function OrbitMark() {
  return (
<svg
        className="brand-mark"
        viewBox="0 0 40 40"
        fill="none"
        stroke="currentColor"
        strokeWidth="2.4"
        strokeLinecap="round"
        aria-hidden="true"
      >
        <path d="M4 16v9m5-14v17m5-13v15m6-12v15m6-18v15m5-19v17m5-12v9" />
        <circle cx="20" cy="8" r="3.5" fill="currentColor" stroke="none" />
      </svg>
  );
}
