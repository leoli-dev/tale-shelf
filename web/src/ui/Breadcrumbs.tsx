import { useSiteStyle } from '../theme/siteAppearance';
import { mobileTrail, type TrailItem } from '../features/navigation/trail';
import { Icon } from './Icon';
import './Breadcrumbs.css';
export function Breadcrumbs({ items, bookReturn }: { items: TrailItem[]; bookReturn?: string }) {
  const orbit = useSiteStyle() === 'orbit-glass';
  const mobile = mobileTrail(items, bookReturn);
  const ancestors = items.slice(0, -1);
  return (
    <div className="breadcrumb-bar">
      {ancestors.some((item) => item.href) && (
        <details
          className="crumbs-overflow"
          onBlur={(event) => {
            if (!(event.relatedTarget instanceof Node) || !event.currentTarget.contains(event.relatedTarget))
              event.currentTarget.removeAttribute('open');
          }}
          onClick={(event) => {
            if ((event.target as Element).closest('a'))
              event.currentTarget.querySelector('summary')?.focus({ preventScroll: true });
          }}
          onKeyDown={(event) => {
            if (event.key === 'Escape') {
              event.preventDefault();
              event.currentTarget.removeAttribute('open');
              event.currentTarget.querySelector('summary')?.focus();
            }
          }}
        >
          <summary aria-label="上级导航">
            {orbit ? <Icon name={bookReturn ? "chevron" : "list"} /> : <><span className="ancestor-label">上级</span>
            <span className="mobile-location">
              {bookReturn
                ? (ancestors.find((item) => item.kind === 'book')?.label ?? mobile.current?.label)
                : mobile.current?.label}
            </span>
            <Icon name="chevron" /></> }
          </summary>
          <nav aria-label="上级位置">
            {ancestors.map((item, index) =>
              item.href ? (
                <a key={index} href={item.href}>
                  {item.label}
                </a>
              ) : (
                <span key={index}>{item.label}</span>
              ),
            )}
          </nav>
        </details>
      )}
      <ol className="crumbs" aria-label="位置">
        {items.map((item, index) => (
          <li key={index} className={item.kind}>
            {index === items.length - 1 && mobile.back && (
              <a className="crumbs-up ts-button ts-icon" href={mobile.back} aria-label="返回上一级">
                <Icon name="back" />
              </a>
            )}
            {item.href ? (
              <a href={item.href} title={item.label}>
                {item.label}
              </a>
            ) : index === items.length - 1 ? (
              <span aria-current="page" title={item.label}>
                {item.label}
              </span>
            ) : (
              <span>{item.label}</span>
            )}
          </li>
        ))}
      </ol>
    </div>
  );
}
