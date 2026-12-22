import { useEffect,useRef,useState,type FormEvent } from 'react';
import { AuthController,validatePassword } from '../../auth/controller';
import { Button } from '../../ui/Button';
export function PasswordForm({ auth, message, autoFocus = true }: { auth:AuthController; message?: string; autoFocus?: boolean }) {
  const [error, setError] = useState('');
  const [saving,setSaving]=useState(false);
  const alertRef = useRef<HTMLParagraphElement>(null);
  const feedback = error || message;
  const failed = !!feedback && feedback !== '密码已修改。';
  useEffect(() => { if (failed) alertRef.current?.focus(); }, [feedback, failed]);
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const data = new FormData(form);
    const current = String(data.get('current') ?? '');
    const next = String(data.get('next') ?? '');
    const confirmation = String(data.get('confirmation') ?? '');
    form.reset();
    const invalid = validatePassword(current, next, confirmation);
    setError(invalid ?? '');
    if (invalid) alertRef.current?.focus();
    else { setSaving(true);void auth.changePassword(current, next).finally(()=>setSaving(false)); }
  }
  return <section className="account-card" aria-labelledby="password-title">
    <h2 id="password-title">修改密码</h2>
    <p id="password-help">新密码须为 12–256 个字符。</p>
    {feedback && <p ref={alertRef} tabIndex={failed ? -1 : undefined} role={failed ? 'alert' : 'status'}>{feedback}</p>}
    <form onSubmit={submit} noValidate aria-describedby="password-help">
      <label>当前密码<input name="current" type="password" autoComplete="current-password" required autoFocus={autoFocus} /></label>
      <label>新密码<input name="next" type="password" aria-describedby="password-help" autoComplete="new-password" required /></label>
      <label>确认新密码<input name="confirmation" type="password" autoComplete="new-password" required /></label>
      <Button variant="primary" type="submit" disabled={saving} title={saving?'正在保存，请稍候':undefined}>{saving?'正在保存…':'保存新密码'}</Button>
    </form>
  </section>;
}

export function PasswordPage({auth,message}:{auth:AuthController;message?:string}) {return <PasswordForm auth={auth} message={message} autoFocus={false}/>;}
