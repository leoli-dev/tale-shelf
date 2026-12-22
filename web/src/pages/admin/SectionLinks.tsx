import { Icon, type IconName } from '../../ui/Icon';
import './SectionLinks.css';

const destinations = {
  providers: [
    ['synthesis', '语音合成', 'wave'],
    ['recognition', '语音识别', 'speaker'],
    ['pronunciation', 'AI 注音', 'settings'],
    ['captions', '跟读字幕', 'list'],
  ],
  provider: [
    ['connection', '连接', 'server'],
    ['presets', '生成预设', 'settings'],
    ['catalog', '声音目录', 'jobs'],
  ],
} satisfies Record<string, [string, string, IconName][]>;

function jump(id: string) {
  const target = document.getElementById(id);
  target?.focus({ preventScroll: true });
  target?.scrollIntoView({
    block: 'start',
    behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth',
  });
}

export function SectionLinks({ page, factory = false }: { page: keyof typeof destinations; factory?: boolean }) {
  const links = factory ? [['connection', '连接', 'server'], ['factory-models', '模型与权限', 'settings']] as [string, string, IconName][] : destinations[page];
  return (
    <nav aria-label="页内导航" className="admin-sections">
      {links.map(([id, label, icon]) => (
        <button type="button" key={id} aria-controls={id} onClick={() => jump(id)}>
          <Icon name={icon} />
          {label}
        </button>
      ))}
    </nav>
  );
}
