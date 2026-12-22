import test from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import {readFileSync} from 'node:fs';
import {createElement as h, act, useEffect} from 'react';
import {create} from 'react-test-renderer';
import {defaults} from '../src/features/reading/preferences-store.ts';
register('./tsx-hooks.mjs',import.meta.url);
const {PreferencesProvider,usePreferences}=await import('../src/features/reading/PreferencesProvider.tsx');
const {ReaderTools}=await import('../src/features/reading/ReaderTools.tsx');
const {Settings}=await import('../src/pages/settings/Settings.tsx');
const {useSiteStyle}=await import('../src/theme/siteAppearance.ts');
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
const system=Object.assign(new EventTarget(),{matches:false});
globalThis.window=Object.assign(new EventTarget(),{matchMedia:()=>system});
const dataset={siteStyle:'reading-room'};
globalThis.document={documentElement:{dataset},querySelector:()=>null};
await import('../src/theme/Theme.tsx');

function fixture(){
  const calls=[];
  let tree,mounts=0;
  const api={requestWithMeta:(path,options)=>new Promise((resolve,reject)=>{
    assert.equal(path,'/me/preferences');
    calls.push({options,resolve,reject});
  })};
  const auth={subscribe(cb){cb({user:{role:'user',display_name:'Reader'}});return ()=>{};}};
  function Probe(){
    useEffect(()=>{mounts++;},[]);
    return h('output',{'data-style':useSiteStyle(),style:usePreferences().paper.variables});
  }
  async function show(actor,reader=false){
    await act(async()=>{
      const view=h(PreferencesProvider,{key:actor,api,actor},h(Probe),reader?h(ReaderTools,{bookmarks:{busy:false}}):h(Settings,{api,auth}));
      if(tree)tree.update(view);else tree=create(view);
    });
    if(reader)await act(async()=>{tree.root.findByProps({'aria-label':'阅读设置',type:'button'}).props.onClick();});
  }
  const choice=(group,value)=>tree.root.findByProps({role:'radiogroup','aria-label':group})
    .findAllByType('input').find(n=>n.props.value===value);
  const choose=(group,value)=>act(async()=>{choice(group,value).props.onChange();});
  return {calls,show,choice,choose,get mounts(){return mounts;},get root(){return tree.root;},
    get probe(){return tree.root.findAllByType('output').find(n=>n.props['data-style']).props;},
    reply:(i,body,etag='"1"')=>act(async()=>{calls[i].resolve({body,etag});}),
    close:()=>act(async()=>{tree.unmount();})};
}

test('ordinary Settings and Aa share live choices, paper samples and system changes without remounts',async()=>{
  const f=fixture();
  await f.show('a');await f.reply(0,defaults);
  const figure=()=>f.root.findByType('figure').props;
  assert.equal(figure()['data-paper'],'theme');
  await f.choose('界面主题','orbit-glass');
  await f.choose('正文文字','brown');
  assert.equal(f.probe['data-style'],'orbit-glass');
  assert.equal(dataset.siteStyle,'orbit-glass');
  const preview=()=>f.root.findByType('figure').props.style;
  assert.equal(preview()['--paper-text'],'var(--tone-brown)');
  await act(async()=>{system.matches=true;system.dispatchEvent(new Event('change'));});
  assert.equal(dataset.theme,'dark');
  assert.equal(preview()['--paper-text'],'var(--tone-brown-light)');
  assert.ok(f.choice('正文文字','brown').parent.findByType('span').children.includes('暖杏'));
  await f.choose('正文背景','blue');
  assert.equal(figure()['data-paper'],'blue');
  assert.equal(preview()['--paper'],'var(--paper-blue)');
  assert.equal(preview()['--paper-text'],'var(--tone-brown)');
  assert.equal(f.choice('正文文字','brown').parent.findByType('i').props.style['--swatch'],preview()['--paper-text']);
  await f.show('a',true);
  assert.equal(f.choice('正文背景','blue').props.checked,true);
  await f.choose('正文文字','theme');
  assert.equal(f.probe.style['--paper-text'],'var(--reading-light)');
  await f.choose('正文背景','theme');
  assert.equal(f.probe.style['--paper-text'],'var(--reading)');
  await f.choose('明暗模式','light');
  assert.equal(dataset.theme,'light');
  assert.equal(f.mounts,1);
  await act(async()=>{window.dispatchEvent(new Event('pagehide'));});
  assert.equal(f.calls.length,2);
  assert.deepEqual(JSON.parse(f.calls[1].options.body),{style:'orbit-glass',theme:'light'});
  assert.equal(f.calls[1].options.keepalive,true);
  await f.close();
  assert.equal(dataset.siteStyle,'reading-room');
  assert.equal(dataset.theme,'dark');
});

for(const reader of [false,true])test(`${reader?'Aa':'Settings'} locks inputs only while re-reading after BFCache or a failed save`,async t=>{
  t.mock.timers.enable({apis:['setTimeout','Date']});
  const f=fixture();
  t.after(f.close);
  const status=()=>f.root.findByProps({className:'reader-settings-status',role:'status'});
  const controls=()=>f.root.findByType('fieldset');
  function checkReading(){
    assert.equal(status().props['aria-live'],'polite');
    assert.deepEqual(status().findByType('span').children,['正在读取设置…']);
    assert.equal(controls().props.disabled,true);
    assert.equal(controls().props['aria-busy'],true);
    assert.equal(controls().props['aria-label'],reader?'阅读设置':'阅读与播放');
    assert.deepEqual(controls().findAll(n=>n.type==='div'&&n.props.className==='reader-settings-field')
      .map(field=>field.findAllByType('span')[0].children.join('')),
      reader?['界面主题','明暗模式','字号','行高','字体','正文宽度']:['界面主题','明暗模式','字号','行高','字体','正文宽度','默认播放速度']);
    assert.ok(controls().findAllByType('input').includes(f.choice('正文背景','blue')));
    assert.equal(controls().findAllByType('input').length,f.root.findAllByType('input').length);
    if(reader){
      const close=f.root.findByProps({'aria-label':'关闭',type:'button'});
      assert.ok(!close.props.disabled);
      assert.equal(controls().findAllByType('button').length,0);
    }
  }
  await f.show('a',reader);
  await f.reply(0,defaults);
  await act(async()=>{window.dispatchEvent(Object.assign(new Event('pageshow'),{persisted:true}));});
  checkReading();
  await f.reply(1,{...defaults,reader_background:'green'},'"2"');
  assert.equal(controls().props.disabled,false);
  assert.equal(f.choice('正文背景','green').props.checked,true);
  await f.choose('正文文字','brown');
  await act(async()=>{t.mock.timers.tick(300);});
  assert.equal(f.calls[2].options.method,'PATCH');
  await act(async()=>{f.calls[2].reject(Error('offline'));});
  const retry=status().findByType('button');
  assert.ok(!retry.props.disabled);
  await act(async()=>{retry.props.onClick();});
  assert.equal(f.calls[3].options.method,undefined);
  await act(async()=>{t.mock.timers.tick(900);});
  checkReading();
  await f.reply(3,{...defaults,reader_background:'green'},'"2"');
  assert.equal(controls().props.disabled,false);
  assert.deepEqual(status().findByType('span').children,['正在保存…']);
  assert.deepEqual(JSON.parse(f.calls[4].options.body),{reader_text:'brown'});
  await f.choose('正文背景','blue');
  assert.equal(f.choice('正文背景','blue').props.checked,true);
  await f.reply(4,{...defaults,reader_background:'green',reader_text:'brown'},'"3"');
  await act(async()=>{t.mock.timers.tick(300);});
  assert.deepEqual(JSON.parse(f.calls[5].options.body),{reader_background:'blue'});
  assert.equal(f.calls[5].options.headers['If-Match'],'"3"');
  assert.equal(f.mounts,1);
});

for(const reader of [false,true])test(`${reader?'Aa':'Settings'} keeps controls disabled without aria-busy after BFCache read failure until retry loads a fresh version`,async t=>{
  t.mock.timers.enable({apis:['setTimeout','Date']});
  const f=fixture();
  t.after(f.close);
  const status=()=>f.root.findByProps({className:'reader-settings-status',role:'status'});
  const controls=()=>f.root.findByType('fieldset');
  await f.show('a',reader);
  await f.reply(0,{...defaults,reader_background:'blue'},'"1"');
  assert.equal(controls().props.disabled,false);
  assert.equal(controls().props['aria-busy'],false);
  assert.equal(f.choice('正文背景','blue').props.checked,true);
  await act(async()=>{window.dispatchEvent(Object.assign(new Event('pageshow'),{persisted:true}));});
  assert.equal(controls().props.disabled,true);
  assert.equal(controls().props['aria-busy'],true);
  await act(async()=>{f.calls[1].reject(Error('offline'));});
  assert.equal(controls().props.disabled,true);
  assert.equal(controls().props['aria-busy'],false);
  assert.equal(f.choice('正文背景','blue').props.checked,true);
  if(!reader)assert.equal(f.root.findByType('figure').props['data-paper'],'blue');
  assert.ok(f.root.findByProps({role:'alert'}));
  const retry=status().findByType('button');
  assert.ok(!retry.props.disabled);
  if(reader)assert.ok(!f.root.findByProps({'aria-label':'关闭',type:'button'}).props.disabled);
  await f.choose('正文背景','yellow');
  assert.equal(f.choice('正文背景','blue').props.checked,true);
  assert.equal(f.choice('正文背景','yellow').props.checked,false);
  await act(async()=>{t.mock.timers.tick(500);});
  assert.equal(f.calls.length,2);
  await act(async()=>{retry.props.onClick();});
  assert.equal(f.calls.length,3);
  assert.equal(f.calls[2].options.method,undefined);
  assert.equal(controls().props.disabled,true);
  assert.equal(controls().props['aria-busy'],true);
  await f.reply(2,{...defaults,reader_background:'blue'},'"4"');
  assert.equal(controls().props.disabled,false);
  assert.equal(controls().props['aria-busy'],false);
  await f.choose('正文背景','yellow');
  assert.equal(f.choice('正文背景','yellow').props.checked,true);
  await act(async()=>{t.mock.timers.tick(300);});
  assert.equal(f.calls.length,4);
  assert.equal(f.calls[3].options.method,'PATCH');
  assert.equal(f.calls[3].options.headers['If-Match'],'"4"');
  assert.deepEqual(JSON.parse(f.calls[3].options.body),{reader_background:'yellow'});
  await f.reply(3,{...defaults,reader_background:'yellow'},'"5"');
  assert.equal(f.mounts,1);
});

for(const reader of [false,true])test(`${reader?'Aa':'Settings'} locks controls without aria-busy after 412 read failure, retries with new ETag, and keeps versioned PATCH failures editable`,async t=>{
  t.mock.timers.enable({apis:['setTimeout','Date']});
  const f=fixture();
  t.after(f.close);
  const status=()=>f.root.findByProps({className:'reader-settings-status',role:'status'});
  const controls=()=>f.root.findByType('fieldset');
  await f.show('a',reader);
  await f.reply(0,{...defaults,reader_background:'blue'},'"1"');
  await f.choose('正文背景','ivory');
  await act(async()=>{t.mock.timers.tick(300);});
  assert.equal(f.calls[1].options.method,'PATCH');
  await act(async()=>{f.calls[1].reject(Error('offline'));});
  assert.equal(controls().props.disabled,false);
  assert.equal(controls().props['aria-busy'],false);
  assert.ok(!status().findByType('button').props.disabled);
  await f.choose('正文背景','yellow');
  assert.equal(f.choice('正文背景','yellow').props.checked,true);
  await act(async()=>{status().findByType('button').props.onClick();});
  await f.reply(2,{...defaults,reader_background:'blue'},'"1"');
  assert.equal(f.calls[3].options.headers['If-Match'],'"1"');
  assert.deepEqual(JSON.parse(f.calls[3].options.body),{reader_background:'yellow'});
  await f.reply(3,{...defaults,reader_background:'yellow'},'"2"');
  await f.choose('正文背景','green');
  await act(async()=>{t.mock.timers.tick(300);});
  assert.equal(f.calls[4].options.headers['If-Match'],'"2"');
  await act(async()=>{f.calls[4].reject({status:412});});
  assert.equal(f.calls.length,6);
  assert.equal(f.calls[5].options.method,undefined);
  assert.equal(controls().props.disabled,true);
  assert.equal(controls().props['aria-busy'],true);
  await act(async()=>{f.calls[5].reject(Error('read failed'));});
  assert.equal(controls().props.disabled,true);
  assert.equal(controls().props['aria-busy'],false);
  assert.equal(f.choice('正文背景','green').props.checked,true);
  assert.ok(f.root.findByProps({role:'alert'}));
  const retry=status().findByType('button');
  assert.ok(!retry.props.disabled);
  if(reader)assert.ok(!f.root.findByProps({'aria-label':'关闭',type:'button'}).props.disabled);
  await f.choose('正文背景','white');
  assert.equal(f.choice('正文背景','white').props.checked,false);
  await act(async()=>{t.mock.timers.tick(500);});
  assert.equal(f.calls.length,6);
  await act(async()=>{retry.props.onClick();});
  assert.equal(f.calls.length,7);
  assert.equal(f.calls[6].options.method,undefined);
  assert.equal(controls().props.disabled,true);
  assert.equal(controls().props['aria-busy'],true);
  await f.reply(6,{...defaults,reader_background:'ivory'},'"9"');
  assert.equal(controls().props.disabled,false);
  assert.equal(controls().props['aria-busy'],false);
  assert.equal(f.choice('正文背景','ivory').props.checked,true);
  await f.choose('正文背景','white');
  await act(async()=>{t.mock.timers.tick(300);});
  assert.equal(f.calls.length,8);
  assert.equal(f.calls[7].options.method,'PATCH');
  assert.equal(f.calls[7].options.headers['If-Match'],'"9"');
  assert.deepEqual(JSON.parse(f.calls[7].options.body),{reader_background:'white'});
  await f.reply(7,{...defaults,reader_background:'white'},'"10"');
  assert.equal(f.mounts,1);
});

for(const reader of [false,true])test(`${reader?'Aa':'Settings'} locks controls without aria-busy after recovery replay 412 read failure until retry loads latest version`,async t=>{
  t.mock.timers.enable({apis:['setTimeout','Date']});
  const f=fixture();
  t.after(f.close);
  const status=()=>f.root.findByProps({className:'reader-settings-status',role:'status'});
  const controls=()=>f.root.findByType('fieldset');
  const base={...defaults,reader_background:'ivory',reader_text:'brown'};
  await f.show('a',reader);
  await f.reply(0,base,'"70"');
  await f.choose('正文背景','blue');
  await act(async()=>{t.mock.timers.tick(300);});
  await act(async()=>{f.calls[1].reject(Error('offline'));});
  await act(async()=>{status().findByType('button').props.onClick();});
  await f.reply(2,base,'"70"');
  assert.equal(f.calls[3].options.method,'PATCH');
  await act(async()=>{f.calls[3].reject({status:412});});
  assert.equal(controls().props.disabled,true);
  assert.equal(controls().props['aria-busy'],true);
  await act(async()=>{f.calls[4].reject(Error('read failed'));});
  assert.equal(controls().props.disabled,true);
  assert.equal(controls().props['aria-busy'],false);
  assert.ok(f.root.findByProps({role:'alert'}));
  const retry=status().findByType('button');
  assert.ok(!retry.props.disabled);
  if(reader)assert.ok(!f.root.findByProps({'aria-label':'关闭',type:'button'}).props.disabled);
  await f.choose('正文文字','ink');
  assert.equal(f.choice('正文文字','brown').props.checked,true);
  assert.equal(f.choice('正文文字','ink').props.checked,false);
  await act(async()=>{t.mock.timers.tick(500);});
  assert.equal(f.calls.length,5);
  await act(async()=>{retry.props.onClick();});
  assert.equal(f.calls.length,6);
  assert.equal(f.calls[5].options.method,undefined);
  await f.reply(5,{...defaults,reader_background:'green',reader_text:'brown'},'"71"');
  assert.equal(controls().props.disabled,false);
  assert.equal(controls().props['aria-busy'],false);
  assert.equal(f.choice('正文背景','green').props.checked,true);
  assert.equal(f.choice('正文文字','brown').props.checked,true);
  await f.choose('正文文字','ink');
  await act(async()=>{t.mock.timers.tick(300);});
  assert.equal(f.calls.length,7);
  assert.equal(f.calls[6].options.headers['If-Match'],'"71"');
  assert.deepEqual(JSON.parse(f.calls[6].options.body),{reader_text:'ink'});
  await f.reply(6,{...defaults,reader_background:'green',reader_text:'ink'},'"72"');
  assert.equal(f.mounts,1);
});

test('account switches reset style before load, reject late responses and offer retry on invalid values',async()=>{
  const f=fixture();
  await f.show('a');await f.reply(0,{...defaults,style:'orbit-glass',theme:'light'});
  await f.choose('正文背景','yellow');
  await act(async()=>{window.dispatchEvent(new Event('pagehide'));});
  await f.show('b');
  assert.equal(dataset.siteStyle,'reading-room');
  assert.equal(dataset.preferenceTheme,'system');
  await f.reply(1,{...defaults,style:'orbit-glass',reader_background:'yellow'},'"2"');
  assert.equal(f.probe['data-style'],'reading-room');
  await f.reply(2,{...defaults,reader_text:'var(--ink)'});
  assert.ok(f.root.findByProps({role:'alert'}));
  await act(async()=>{f.root.findAllByType('button').find(b=>b.children.includes('没能保存，重试')).props.onClick();});
  await f.reply(3,{...defaults,style:'orbit-glass',reader_background:'green'});
  assert.equal(f.probe.style['--paper'],'var(--paper-green)');
  assert.equal(dataset.siteStyle,'orbit-glass');
  await f.close();
});

test('Settings and Aa show localized theme names while saving the existing machine values',async()=>{
  system.matches=false;
  await act(async()=>{system.dispatchEvent(new Event('change'));});
  for(const reader of [false,true]){
    const f=fixture();
    await f.show('a',reader);await f.reply(0,defaults);
    const group=()=>f.root.findByProps({role:'radiogroup','aria-label':'界面主题'});
    const inputs=group().findAllByType('input');
    assert.deepEqual(inputs.map(input=>input.props.value),['reading-room','orbit-glass']);
    assert.deepEqual(group().findAllByType('label').map(label=>label.findByType('span').children.filter(child=>typeof child==='string').join('')),['阅览室','星轨琉璃']);
    assert.ok(inputs.every(input=>input.props.type==='radio'));
    assert.equal(inputs[0].props.checked,true);
    assert.equal(inputs[1].props.checked,false);
    await f.choose('界面主题','orbit-glass');
    assert.equal(f.choice('界面主题','orbit-glass').props.checked,true);
    assert.equal(f.choice('界面主题','reading-room').props.checked,false);
    assert.equal(dataset.siteStyle,'orbit-glass');
    await act(async()=>{window.dispatchEvent(new Event('pagehide'));});
    assert.deepEqual(JSON.parse(f.calls.at(-1).options.body),{style:'orbit-glass'});
    await f.close();
    assert.equal(dataset.siteStyle,'reading-room');
  }
});

test('settings preview exposes every paper choice for fixed-paper protection',async()=>{
  const f=fixture();
  await f.show('a');await f.reply(0,defaults);
  const marker=()=>f.root.findByType('figure').props['data-paper'];
  assert.equal(marker(),'theme');
  for(const value of ['white','ivory','yellow','blue','green']){
    await f.choose('正文背景',value);
    assert.equal(marker(),value);
  }
  await f.choose('正文背景','theme');
  assert.equal(marker(),'theme');
  await f.close();
});

const mobileCss=readFileSync(new URL('../src/mobile.css',import.meta.url),'utf8');
test('Reading Room phone Aa typography stays on the trigger glyph and leaves panel labels alone',()=>{
  const matched=[...mobileCss.matchAll(/([^{}]+)\{([^{}]+)\}/g)]
    .map(([,selector,body])=>({selector:selector.replace(/\s+/g,' ').trim(),body}))
    .filter(rule=>/font:\s*20px\/22px\s+Georgia,\s*serif/.test(rule.body));
  assert.equal(matched.length,1);
  assert.match(matched[0].selector,/\.reader-controls\s*>\s*button\[aria-label=['"]阅读设置['"]\]\s*>\s*span:first-child$/);
  assert.doesNotMatch(matched[0].selector,/\[aria-label=['"]阅读设置['"]\]\s+span:first-child/);
  assert.doesNotMatch(matched[0].selector,/fieldset/);
  assert.match(mobileCss,/\.reader-controls \.tool-caption\s*\{\s*display:\s*inline;\s*\}/);
});
