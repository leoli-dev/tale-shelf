// Build a self-contained, read-only API reference on stdout.
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

const read = (name) => readFileSync(new URL(name, import.meta.url), 'utf8');
const raw = read('../../api/openapi.yaml');
const spec = JSON.parse(raw);
const labels = JSON.parse(read('zh-CN.json'));

function escapeText(text) {
  return text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
}

function embed(id, data) {
  // A literal closing script tag in a description must remain plain JSON.
  const json = JSON.stringify(data).replaceAll('<', '\\u003c').replaceAll('>', '\\u003e');
  return `<script id="${id}" type="application/json">${json}</script>`;
}

const slots = {
  BRAND_SVG: Buffer.from(read('../../web/public/brand/mark.svg')).toString('base64'),
  API_VERSION: escapeText(spec.info.version),
  OAS_VERSION: escapeText(spec.openapi),
  SPEC_HASH: createHash('sha256').update(raw).digest('hex'),
  LICENSE_ID: escapeText(spec.info.license.identifier),
  PROJECT_NOTICE: escapeText(read('../../NOTICE')),
  LICENSE_TEXT: escapeText(read('../../LICENSE')),
  '<!-- STYLE -->': `<style>${read('reader.css')}</style>`,
  '<!-- SOURCE -->': embed('source', spec),
  '<!-- LABELS -->': embed('labels', labels),
  '<!-- SCRIPT -->': `<script>${read('reader.js')}</script>`,
};

const pattern = new RegExp(Object.keys(slots).join('|'), 'g');
process.stdout.write(read('index.html').replace(pattern, (key) => slots[key]));
