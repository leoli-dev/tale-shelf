import fs from 'node:fs';
import { spawnSync } from 'node:child_process';
import assert from 'node:assert/strict';
const cases = [
  ['css','.probe{color:#fff}','color'],
  ['css','.probe{font-size:21px}','font-size'],
  ['css','.probe{FONT-SIZE:21PX}','font-size'],
  ['css','.probe{font:italic 700 21PX/24px var(--sans)}','font-size'],
  ['tsx',"const probe=<div style={{color:'red'}}/>;",'inline-style'],
  ['tsx',"const probe=<div style={{'--x':'linear-gradient(red, blue)',color: fn(1,2)}}/>;",'inline-style'],
  ['tsx',"const probe=<div style={{'--x':'linear-gradient(red, blue)', '--y': fn(1,{a:2,b:3})} as CSSProperties}/>;",null],
  ['css','.probe{font:600 15PX/24px var(--sans)}',null],
];
for (const [extension,body,rule] of cases) {
  const file=`web/src/guard-probe.${extension}`;
  try {
    fs.writeFileSync(file,body);
    const result=spawnSync(process.execPath,['ci/fe-guard.mjs'],{encoding:'utf8'});
    assert.equal(result.status,rule?1:0,result.stderr);
    if(rule) assert.ok(result.stderr.includes(`${file}:${rule}`));
  } finally { fs.rmSync(file,{force:true}); }
}
console.log('FE guard: eight alternate-syntax and custom-property probes passed');
