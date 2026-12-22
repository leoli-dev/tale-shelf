import './controls.css';

export function Switch({ label, checked, onChange, disabled, hideLabel=false, id, field, describedBy, invalid }: {
  label: string; checked: boolean; onChange: (checked: boolean) => void; disabled?: boolean; hideLabel?:boolean; id?:string;field?:string;describedBy?:string;invalid?:boolean;
}) {
  return <button id={id} data-field={field} aria-describedby={describedBy} aria-invalid={invalid||undefined} type="button" className="ts-switch" role="switch" aria-checked={checked}
    disabled={disabled} aria-label={hideLabel?label:undefined} onClick={() => onChange(!checked)}>
    <span aria-hidden="true" />{!hideLabel&&label}
  </button>;
}
