import type { ReactNode } from 'react';
import './controls.css';

export function Tag({ children }: { children: ReactNode }) {
  return <span className="ts-tag">{children}</span>;
}
