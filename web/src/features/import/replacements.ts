import type {components} from '../../api/schema';
import type {ImportFile} from './types';

export type Replacement = {label: string; count: number};
type ConfirmedFile = NonNullable<components['schemas']['ImportCommit']['confirmed_factory_replacements']>[number];

// Paste previews stay on this device until save. Keep in sync with
// src/tts/factory/symbols.rs. The server checks the count against the original.
export function previewPaste(sourceText: string) {
  const normalized = sourceText.replace(/^\uFEFF/u, '').replace(/\r\n?/g, '\n');
  if (Array.from(normalized).length > 500000) throw new Error('每节正文不能超过五十万字。');
  let count = 0;
  const text = normalized.replace(/[\[\]\u0000-\u0008\u000B\u000C\u000E-\u001F]|(?<=<)\||\|(?=>)/gu, c => {
    count++;
    return c === '[' ? '【' : c === ']' ? '】' : c === '|' ? '｜' : ' ';
  });
  return {text, sourceText, factory_replacement_count: count};
}

export function replacementCount(value: unknown): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0 || value > 500000) {
    throw new Error('无法核对符号替换数量，请重新预览。');
  }
  return value;
}

export function folderReplacements(files: readonly ImportFile[]): (Replacement & ConfirmedFile)[] {
  return files.flatMap(file => {
    const count = file.factory_replacement_count ?? 0;
    if (file.status !== 'ready' || !file.encoding || !count) return [];
    return [{idx: file.idx, encoding: file.encoding, count, label: file.rel_path}];
  }).sort((a, b) => a.idx - b.idx);
}

// Submit only the reviewed file identities, never filenames or excerpts.
export function confirmationFields(files: readonly ConfirmedFile[]) {
  return files.length ? {
    confirmed_factory_replacements: files.map(({idx, encoding, count}) => ({idx, encoding, count})),
  } : {};
}
