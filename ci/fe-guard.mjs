import fs from 'node:fs';
import path from 'node:path';
import ts from '../web/node_modules/typescript/lib/typescript.js';
const sizes = new Set([11.5,12,12.5,13,13.5,14,14.5,15,16,17,17.5,18,19,20,22,26,30,32]);
const exceptions = fs.readFileSync('ci/fe-guard.allow','utf8').split('\n').filter(Boolean).map(line=>line.split(':'));
let failures = 0;
function fail(file,rule) {
  if (exceptions.some(([p,r,reason])=>p===file&&r===rule&&reason)) return;
  console.error(`${file}:${rule}`); failures++;
}
function expression(node) {
  while (node && (ts.isAsExpression(node)||ts.isSatisfiesExpression(node)||ts.isParenthesizedExpression(node))) node=node.expression;
  return node;
}
function checkTsx(file,source) {
  const tree=ts.createSourceFile(file,source,ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
  function visit(node) {
    if ((ts.isJsxOpeningElement(node)||ts.isJsxSelfClosingElement(node)) && node.tagName.getText(tree)==='svg' && file!=='web/src/ui/Icon.tsx') fail(file,'svg');
    if (ts.isJsxAttribute(node) && node.name.getText(tree)==='style') {
      const object=expression(node.initializer && ts.isJsxExpression(node.initializer) ? node.initializer.expression : undefined);
      if (!object || !ts.isObjectLiteralExpression(object) || !object.properties.every(prop=>ts.isPropertyAssignment(prop)&&ts.isStringLiteral(prop.name)&&prop.name.text.startsWith('--'))) fail(file,'inline-style');
    }
    ts.forEachChild(node,visit);
  }
  visit(tree);
}
function walk(dir) {
  for (const entry of fs.readdirSync(dir,{withFileTypes:true})) {
    const file=path.posix.join(dir,entry.name);
    if (entry.isDirectory()) { walk(file);continue; }
    if (['web/src/theme/tokens.css','web/src/theme/noto-serif-sc.css'].includes(file)) continue;
    const source=fs.readFileSync(file,'utf8');
    if (file.endsWith('.css')) {
      const css=source.replace(/\/\*[\s\S]*?\*\//g,'');
      if (/#[\da-f]{3,8}\b|\b(?:rgba?|hsla?)\s*\(/i.test(css)) fail(file,'color');
      for (const declaration of css.matchAll(/\b(font-size|font)\s*:\s*([^;}]+)/gi)) {
        const sizePart=declaration[1].toLowerCase()==='font'?declaration[2].split('/')[0]:declaration[2];
        for (const value of sizePart.matchAll(/([\d.]+)px\b/gi)) if (!sizes.has(Number(value[1]))) fail(file,'font-size');
      }
    }
    if (file.endsWith('.tsx')) checkTsx(file,source);
  }
}
walk('web/src');
const deps=Object.keys(JSON.parse(fs.readFileSync('web/package.json')).dependencies??{}).sort();
if (JSON.stringify(deps)!==JSON.stringify(['react','react-dom'])) fail('web/package.json','dependencies');
if (failures) process.exit(1);
console.log('FE guard: passed');
