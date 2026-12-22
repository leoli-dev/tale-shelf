import { Icon, type IconName } from './Icon';
import './Signal.css';

/** 仅作装饰，继续使用页面标题作为无障碍描述。 */
export function Signal({ icon }: { icon: IconName }) {
  return (
    <div className="signal" aria-hidden="true">
      <span>
        <Icon name={icon} />
      </span>
    </div>
  );
}
