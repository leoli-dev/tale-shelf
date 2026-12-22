import type { ComponentPropsWithRef } from 'react';
import './controls.css';

type Props = ComponentPropsWithRef<'button'> & (
  { variant?: 'primary' | 'secondary' | 'danger' } | { variant: 'icon'; 'aria-label': string }
);

export function Button({ variant = 'secondary', className = '', type = 'button', ...props }: Props) {
  return <button {...props} title={props.title??(props.disabled?'正在处理，请稍候':undefined)} type={type} className={`ts-button ts-${variant} ${className}`} />;
}
