import { useId, type CSSProperties } from 'react';
import { Icon } from '../../ui/Icon';
import { backgrounds } from './paper';
import { usePreferences, type Preferences } from './PreferencesProvider';

function Swatches<T extends string>({label, value, options, color, change}: {
  label: string;
  value: T;
  options: {value:T; label:string}[];
  color: (value:T)=>string;
  change: (value:T)=>void;
}) {
  const name = useId();
  return <div className="paper-choices" role="radiogroup" aria-label={label}>
    {options.map(option => <label key={option.value}>
      <input type="radio" name={name} value={option.value} checked={value === option.value}
        onChange={() => change(option.value)} />
      <span>
        <i aria-hidden="true" style={{'--swatch':color(option.value)} as CSSProperties} />
        {option.label}
        {value === option.value && <Icon name="check" />}
      </span>
    </label>)}
  </div>;
}

const papers = Object.entries(backgrounds).map(([value,label])=>({
  value: value as Preferences['reader_background'], label,
}));

export function PaperControls() {
  const {prefs, paper, change} = usePreferences();
  return <section className="paper-controls" aria-label="正文配色">
    <h3>正文配色</h3>
    <div className="paper-caption">背景</div>
    <Swatches label="正文背景" value={prefs.reader_background} options={papers}
      color={paper.background} change={reader_background=>change({reader_background})} />
    <div className="paper-caption">文字 <small>{paper.dark ? '深色纸面使用浅色文字' : '深色纸面会自动换用同色系浅色'}</small></div>
    <Swatches label="正文文字" value={prefs.reader_text} options={paper.labels}
      color={paper.text} change={reader_text=>change({reader_text})} />
  </section>;
}
