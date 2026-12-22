import {
  factoryDiagnosticLocation,
  factoryDiagnosticMessage,
  type FactoryDiagnostic,
} from './factory';

/** 显示安全的坐标诊断。只在已加载的当前用户正文内定位，不能回显服务端传来的文字。 */
export function FactoryDiagnosticNotice({
  diagnostic,
  sectionLabel,
  text,
}: {
  diagnostic: FactoryDiagnostic;
  sectionLabel?: string;
  text?: string | null;
}) {
  const excerpt = text && ['text', 'readings', 'breaks'].includes(diagnostic.field)
    ? factoryDiagnosticLocation(diagnostic, text)
    : null;
  return (
    <div className="factory-diagnostic" role="alert">
      <p>{factoryDiagnosticMessage(diagnostic, {sectionLabel})}</p>
      {excerpt && (
        <p>
          <b>{excerpt.position}</b>：{excerpt.before}
          <mark>{excerpt.target || '（空白）'}</mark>
          {excerpt.after}
        </p>
      )}
    </div>
  );
}
