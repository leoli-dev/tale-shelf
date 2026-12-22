import { useEffect, useState } from 'react';
import type { Api } from '../library/data';
import { ApiError, isSessionFailure } from '../../api/client.ts';
import type { Timings } from './read-along-data.ts';
import { audioTimingsView, legacyForRevision, type RevisionIndex, type TimingIdentity } from './word-timings.ts';

export function useReadAlong(api: Api, enabled: boolean, rendition: string | undefined, generation: string, index: RevisionIndex, identity?: TimingIdentity) {
  const [result, setResult] = useState<{ api?: Api; key: string; value: Timings | null; error: string; status?: string; audioIncomplete?: 'reject' | 'warning' }>({ key: '', value: null, error: '' });
  const [attempt, setAttempt] = useState(0);
  const key = enabled && rendition ? `${rendition}:${generation}` : '';
  useEffect(() => {
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let fingerprint = '';
    let reading = false, again = false, failures = 0;
    setResult({ api, key, value: null, error: '' });
    async function read() {
      if (!key || !rendition || abort.signal.aborted) return;
      if (reading) { again = true; return; }
      if (typeof document !== 'undefined' && document.hidden) { timer = setTimeout(() => void read(), 15000); return; }
      reading = true;
      try {
      let value: Timings | null = null, status: string | undefined, incomplete: 'reject' | 'warning' | undefined;
      try {
        const response = await api.requestWithMeta('/audio/{id}/timings', { pathParams: { id: rendition }, signal: abort.signal });
        value = audioTimingsView(response.body, response.headers, rendition, index, identity);
        status = value.alignment;
        incomplete = value.audioIncomplete;
      } catch (error) {
        if (abort.signal.aborted || isSessionFailure(error) || error instanceof ApiError && error.kind === 'stale-session') return;
        // Sidecar readiness never disables authorized stored-chunk playback.
        try {
          value = legacyForRevision(await api.request('/audio/{id}/timings', { pathParams: { id: rendition }, query: { format: 'stored-chunks-v1' }, signal: abort.signal }), rendition, index);
          if (identity && (value.section_id !== identity.section || value.revision_id !== identity.revision || value.current_revision_id !== identity.current)) { value = null; throw Error('Stale timing identity'); }
          const alignment = await api.request('/audio/{id}/alignment', { pathParams: { id: rendition }, signal: abort.signal }) as { status?: string; audio_incomplete?: { level?: string } };
          if (['queued', 'running', 'done', 'failed'].includes(alignment?.status ?? '')) status = alignment.status;
          // the fallback path learns the verdict from /alignment itself.
          const level = alignment?.audio_incomplete?.level;
          if (level === 'reject' || level === 'warning') incomplete = level;
        } catch (error) {
          if (isSessionFailure(error) || error instanceof ApiError && error.kind === 'stale-session') return;
          /* A usable chunk remains usable when status is uncertain. */
        }
      }
      if (abort.signal.aborted) return;
      const next = { key, value, status, audioIncomplete: incomplete, error: value ? '' : '跟读位置没有加载出来，请重试。' };
      const signature = JSON.stringify(next);
      if (signature !== fingerprint) { fingerprint = signature; setResult({ ...next, api }); }
      failures = value ? 0 : failures + 1;
      // Terminal sidecars can be large. Explicit alignment changes and returning
      // visibility revalidate immediately; quiet terminal reads back off.
      const delay = !value ? Math.min(30000, 3000 * 2 ** Math.min(failures - 1, 4)) : status === 'queued' || status === 'running' ? 3000 : status === 'failed' ? 15000 : 30000;
      timer = setTimeout(() => void read(), delay);
      } finally {
        reading = false;
        if (again && !abort.signal.aborted) { again = false; clearTimeout(timer); timer = setTimeout(() => void read(), 0); }
      }
    }
    const refresh = (event: Event) => {
      if (event.type === 'taleshelf:alignment-changed' && (event as CustomEvent<string>).detail !== rendition) return;
      if (typeof document !== 'undefined' && document.hidden) return;
      clearTimeout(timer); failures = 0;
      if (reading) again = true;
      else { clearTimeout(timer); timer = setTimeout(() => void read(), 0); }
    };
    if (key && typeof window !== 'undefined') window.addEventListener('taleshelf:alignment-changed', refresh);
    if (key && typeof document !== 'undefined') document.addEventListener('visibilitychange', refresh);
    void read();
    return () => { abort.abort(); clearTimeout(timer); if (typeof window !== 'undefined') window.removeEventListener('taleshelf:alignment-changed', refresh); if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', refresh); };
  }, [api, key, rendition, attempt, index, identity]);
  return { ...(result.key === key && result.api === api ? result : { key, value: null, error: '', status: undefined, audioIncomplete: undefined }), retry: () => setAttempt(n => n + 1) };
}
