import { useId, useLayoutEffect, useRef } from 'react';
import './controls.css';

interface Props<T extends string> {
  label: string;
  value: T;
  options: readonly {
    value: T;
    label: string;
    count?: number | string;
    disabled?: boolean;
    title?: string;
  }[];
  onChange: (value: T) => void;
}

export function Segmented<T extends string>({ label, value, options, onChange }: Props<T>) {
  const name = useId();
  const group = useRef<HTMLDivElement>(null);
  // A single sliding lens tracks variable labels, counts and wrapped rows.
  useLayoutEffect(() => {
    const root = group.current;
    if (!root) return;
    const measure = (slide = false) => {
      const choice = root.querySelector<HTMLInputElement>('input:checked')?.parentElement;
      if (!choice) {
        root.removeAttribute('data-measured');
        return;
      }
      const rect = {
        x: choice.offsetLeft,
        y: choice.offsetTop,
        w: choice.offsetWidth,
        h: choice.offsetHeight,
      };
      const properties = Object.entries(rect);
      if (
        root.hasAttribute('data-measured') &&
        properties.every(([key, n]) => root.style.getPropertyValue('--' + key) === n + 'px')
      )
        return;
      root.toggleAttribute('data-sliding', slide && root.hasAttribute('data-measured'));
      for (const [key, n] of properties) root.style.setProperty('--' + key, n + 'px');
      root.toggleAttribute('data-measured', true);
    };
    measure(true);
    const observer = new ResizeObserver(() => measure());
    observer.observe(root);
    root.querySelectorAll('label').forEach((label) => observer.observe(label));
    return () => observer.disconnect();
  }, [value, options.length]);
  return (
    <div ref={group} role="radiogroup" aria-label={label} className="ts-segmented">
      {options.map((option) => (
        <label key={option.value} title={option.disabled ? option.title : undefined}>
          <input
            disabled={option.disabled}
            type="radio"
            name={name}
            value={option.value}
            checked={value === option.value}
            onChange={() => onChange(option.value)}
          />
          <span>
            {option.label}
            {option.count !== undefined && <span className="n">{option.count}</span>}
          </span>
        </label>
      ))}
    </div>
  );
}
