'use strict';
const $ = (id) => document.getElementById(id);
const spec = JSON.parse($('source').textContent),
  labels = JSON.parse($('labels').textContent);
const defs = spec.components.schemas,
  titles = labels.ops,
  groups = labels.groups;
const el = (name, c = '', txt = '') => {
  const x = document.createElement(name);
  if (c) x.className = c;
  if (txt !== undefined) x.textContent = txt;
  return x;
};
const btn = (txt, c, fn) => {
  const b = el('button', c, txt);
  b.type = 'button';
  b.onclick = fn;
  return b;
};
const obj = (x) =>
  x.$ref
    ? x.$ref
        .substring(2)
        .split('/')
        .reduce((o, k) => o[k], spec)
    : x;
function refs(x) {
  const box = el('div', 'refs'),
    names = new Set();
  for (const match of JSON.stringify(x).matchAll(/#\/components\/schemas\/([^"]+)"/g))
    names.add(match[1]);
  for (const name of names) if (defs[name]) box.append(btn(name + ' ↗', 'ref', () => model(name)));
  return box;
}
function jsonview(o) {
  const x = el('pre', '', JSON.stringify(o, null, 2));
  x.tabIndex = 0;
  return x;
}
function model(name) {
  const select = $('modelSelect');
  select.value = name;
  $('dialogTitle').textContent = '数据结构 · ' + Object.keys(defs).length;
  $('modelBody').replaceChildren(refs(defs[name]), jsonview(defs[name]));
  if (!$('schemaDialog').open) $('schemaDialog').showModal();
  $('schemaDialog').scrollTop = 0;
}
for (const name of Object.keys(defs).sort()) $('modelSelect').add(new Option(name, name));
$('modelSelect').onchange = (e) => model(e.target.value);
$('modelOpen').onclick = $('schemas').onclick = () =>
  model('Session' in defs ? 'Session' : $('modelSelect').value);
$('closeDialog').onclick = () => $('schemaDialog').close();
function collapsible(parent, key, label, open = false) {
  const d = el('details', 'sub');
  d.open = open;
  const summ = el('summary');
  if (key) summ.append(el('strong', '', key));
  summ.append(document.createTextNode(label));
  d.append(summ);
  const content = el('div', 'inner');
  d.append(content);
  parent.append(d);
  return content;
}
function body(parent, message) {
  if (message.headers) {
    const h = collapsible(parent, '', '响应头 · ' + Object.keys(message.headers).join('、'));
    h.append(jsonview(message.headers));
  }
  const content = message.content || {};
  for (const [media, value] of Object.entries(content)) {
    parent.append(el('p', 'detailId', media));
    if (value.example !== undefined) parent.append(el('b', '', '示例'), jsonview(value.example));
    if (value.examples) parent.append(jsonview(value.examples));
    if (value.schema) {
      const schema = obj(value.schema);
      const props = Object.keys(schema.properties || {});
      if (props.length > 0) parent.append(el('p', 'introdetail', '字段　' + props.join('、')));
      parent.append(refs(value.schema), jsonview(schema));
      if (value.schema.$ref) parent.append(refs(schema));
    }
  }
}
function render(row) {
  const { op, path, method } = row,
    panel = el('div', 'panel');
  const write = !['GET', 'HEAD'].includes(method);
  const admin = path.startsWith('/admin/');
  panel.append(el('p', 'introdetail', op.summary), el('p', 'detailId', op.operationId));
  if (op.description) panel.append(el('p', 'desc', op.description));
  const auth = el('div', 'auth');
  const access = admin
    ? '管理员'
    : !op.security?.length
      ? '无需登录'
      : path === '/auth/login'
        ? '匿名会话'
        : '已登录账号';
  auth.append(el('b', '', access));
  const security = Object.keys(op.security?.[0] || {}).map((k) => spec.components.securitySchemes[k]);
  const headers = new Set(security.map((s) => s.name));
  if (write) headers.add('Origin');
  for (const name of headers) auth.append(el('code', '', name));
  panel.append(auth);
  const params = [...(spec.paths[path].parameters || []), ...(op.parameters || [])].map(obj);
  if (params.length) {
    panel.append(el('h3', '', '请求参数'));
    for (const p of params) {
      const r = el('div', 'pRow'),
        info = el('div');
      const a = el('div');
      a.append(el('code', '', p.name));
      if (p.required) a.append(el('em', '', '　必填'));
      const t = el(
        'div',
        '',
        { path: '路径', cookie: 'Cookie', query: '查询', header: '请求头' }[p.in] || p.in,
      );
      const desc = p.description || p.schema?.description || '';
      info.append(el('p', '', desc));
      const s = { ...p.schema };
      delete s.description;
      if (Object.keys(s).length > 0) info.append(el('p', 'detailId', JSON.stringify(s)));
      if (p.example !== undefined) info.append(el('p', '', JSON.stringify(p.example)));
      r.append(a, t, info);
      panel.append(r);
    }
  }
  if (op.requestBody) {
    const b = obj(op.requestBody);
    panel.append(el('h3', '', '请求体' + (b.required ? ' · 必填' : ' · 可选')));
    if (b.description) panel.append(el('p', '', b.description));
    body(panel, b);
  }
  panel.append(el('h3', '', '响应'));
  for (const [code, item] of Object.entries(op.responses)) {
    const message = obj(item);
    const d = collapsible(panel, code, message.description || '', false);
    body(d, message);
    if (!d.childNodes.length) d.append(el('p', 'introdetail', '规范未定义响应体。'));
  }
  collapsible(panel, '', '查看操作的完整 OpenAPI 定义').append(jsonview(op));
  return panel;
}
const data = [];
for (const [path, obj] of Object.entries(spec.paths)) {
  for (const [v, op] of Object.entries(obj)) {
    if (!op?.operationId) continue;
    const method = v.toUpperCase(),
      tag = op.tags?.[0] || 'Other',
      title = titles[op.operationId] || op.summary;
    const haystack = [
      title,
      tag,
      groups[tag],
      method,
      '/api/v1' + path,
      op.operationId,
      op.summary,
      op.description || '',
      Object.keys(op.responses).join(' '),
      ...(op.parameters || []).map((x) => x.name || x.$ref),
    ]
      .join(' ')
      .toLowerCase();
    data.push({ path, op, method, tag, title, haystack });
  }
}
let current = '',
  active = null;
const buttons = [],
  sections = [];
function addTopic(key, label, n) {
  const b = btn(label, '', () => filterTopic(key));
  b.append(el('span', '', n));
  $('topics').append(b);
  buttons.push([key, b]);
  $('topicsMini').add(new Option(label, key));
}
addTopic('', '全部接口', data.length);
const ordered = [...new Set([...Object.keys(groups), ...data.map((row) => row.tag)])];
for (const tag of ordered) {
  const rows = data.filter((x) => x.tag === tag);
  const section = el('section', 'section'),
    head = el('div', 'heading'),
    list = el('div', 'records');
  if (!rows.length) continue;
  addTopic(tag, groups[tag] || tag, rows.length);
  head.append(el('h2', '', groups[tag] || tag), el('small', '', tag));
  section.append(head, list);
  $('groups').append(section);
  sections.push({ tag, section, rows });
  for (const item of rows) {
    const d = el('details', 'row'),
      sm = el('summary');
    d.id = 'op-' + item.op.operationId;
    sm.append(
      el('code', 'verb ' + item.method.toLowerCase(), item.method),
      el('code', 'path', item.path),
      el('span', 'title', item.title),
    );
    if (item.op.deprecated) sm.lastChild.append(el('span', 'badge', '已弃用'));
    d.append(sm);
    list.append(d);
    item.node = d;
    d.ontoggle = () => {
      if (!d.open) return;
      if (!d.querySelector('.panel')) d.append(render(item));
      if (active && active !== d) {
        active.open = false;
        if (d.getBoundingClientRect().top < $('q').getBoundingClientRect().bottom)
          d.scrollIntoView({ block: 'start' });
      }
      active = d;
    };
  }
}
const empty = el('div', 'empty', '没有匹配的接口。请调整关键词，或重置筛选条件。');
$('groups').append(empty);
function apply() {
  const terms = $('q').value.trim().toLowerCase().split(/\s+/),
    method = $('methods').value;
  let n = 0;
  for (const group of sections) {
    let count = 0;
    for (const row of group.rows) {
      const match =
        (!current || row.tag === current) &&
        (!method || method === row.method) &&
        terms.every((t) => row.haystack.includes(t));
      row.node.hidden = !match;
      if (!match) row.node.open = false;
      else count++;
    }
    group.section.hidden = count === 0;
    n += count;
  }
  $('count').textContent =
    n === data.length
      ? Object.keys(spec.paths).length + ' 条路径 · ' + data.length + ' 项操作'
      : '匹配 ' + n + ' / ' + data.length + ' 项';
  empty.hidden = !!n;
  for (const [tag, b] of buttons) b.setAttribute('aria-pressed', String(tag === current));
  $('topicsMini').value = current;
  window.scrollTo(0, 0);
}
function filterTopic(tag) {
  current = tag;
  apply();
}
$('q').oninput = apply;
$('methods').onchange = apply;
$('topicsMini').onchange = (e) => filterTopic(e.target.value);
function reset() {
  if (active) active.open = false;
  $('q').value = '';
  $('methods').value = '';
  filterTopic('');
}
$('reset').onclick = reset;
$('start').onclick = () => {
  reset();
  const first = $('op-get_auth_session');
  first.open = true;
  first.scrollIntoView({ block: 'start' });
  first.firstChild.focus({ preventScroll: true });
};
document.addEventListener('keydown', (e) => {
  if (
    e.key === '/' &&
    !e.ctrlKey &&
    !e.metaKey &&
    !e.altKey &&
    !$('schemaDialog').open &&
    e.target.tagName !== 'INPUT'
  ) {
    e.preventDefault();
    $('q').focus();
  }
});
apply();
