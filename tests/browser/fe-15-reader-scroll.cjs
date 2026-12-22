// Run via fe-15-reader-scroll.sh: pinned Linux Thorium, synthetic APIs only.
const {chromium}=require('playwright-core');
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const {executablePath}=require('./design-compare.cjs');
const out=process.env.EVIDENCE_DIR;
const results=[];
let activePage,activeVariant,stage='setup';
const wav=Buffer.alloc(44+120*8000,128);
wav.write('RIFF',0);wav.writeUInt32LE(wav.length-8,4);wav.write('WAVEfmt ',8);wav.writeUInt32LE(16,16);wav.writeUInt16LE(1,20);wav.writeUInt16LE(1,22);wav.writeUInt32LE(8000,24);wav.writeUInt32LE(8000,28);wav.writeUInt16LE(1,32);wav.writeUInt16LE(8,34);wav.write('data',36);wav.writeUInt32LE(wav.length-44,40);
async function ready(page,origin){
 for(let n=0;n<90;n++)try{const response=await page.request.get(origin);if(response.ok())return;}catch{}finally{await page.waitForTimeout(500);}
 throw Error(`Vite unavailable: ${origin}`);
}
async function measure(page,run){
 await page.evaluate(()=>{window.__bodyRenders=0;window.__probe.calls=[];window.__probe.longtasks=[];window.__probe.events=[];});
 await run();await page.waitForTimeout(250);
 return page.evaluate(()=>({renders:window.__bodyRenders,calls:window.__probe.calls,longtasks:window.__probe.longtasks,events:window.__probe.events,scroll:document.querySelector('.section-main').scrollTop}));
}
async function touch(page,cdp,startOnly=false){
 // The FE-19 compact dock plus return row covers the old fixed y=690.
 // Exercise reader scrolling on both trees with the same 480px native drag.
 const start=await page.evaluate(()=>{
  const dock=document.querySelector('.p0-player')?.getBoundingClientRect();
  // Reserve room for the 52px return row that can appear on the first move.
  const y=Math.min(600,(dock?.top??innerHeight)-80);
  return {y,reader:!!document.elementFromPoint(220,y)?.closest('.section-main')};
 });
 assert.equal(start.reader,true,'native drag must start on the reader, above dock controls');
 await cdp.send('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{x:220,y:start.y}]});
 if(startOnly)return;
 for(let y=start.y-40;y>=start.y-480;y-=40){await cdp.send('Input.dispatchTouchEvent',{type:'touchMove',touchPoints:[{x:220,y}]});await page.waitForTimeout(20);}
 await cdp.send('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});
 await page.waitForTimeout(250);
}
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage','--autoplay-policy=no-user-gesture-required']});
 try{
 assert.equal(browser.version(),'138.0.7204.303');
 for(const variant of ['baseline','web']){
  const context=await browser.newContext({viewport:{width:390,height:844},hasTouch:true,isMobile:true,colorScheme:'light'});
  const page=await context.newPage(),errors=[];
  activePage=page;activeVariant=variant;page.setDefaultTimeout(30000);
  const checkpoint=name=>{stage=name;console.log(variant,name);};
  page.on('pageerror',e=>{errors.push(String(e));console.error('PAGE ERROR',String(e));});
  // Count actual body function executions without adding instrumentation to
  // production code. The same Vite module transformation applies to both trees.
  await page.route('**/src/features/reading/ReadAlong.tsx',async route=>{
   const response=await route.fetch(),source=await response.text();
   assert.match(source,/const player = usePlayer\(\)/);
   await route.fulfill({response,body:source.replace('const player = usePlayer()','window.__bodyRenders = (window.__bodyRenders || 0) + 1; const player = usePlayer()')});
  });
  await page.route('**/api/v1/audio/a/file',route=>{
   const range=/^bytes=(\d+)-(\d*)$/.exec(route.request().headers().range||'');
   const start=range?Number(range[1]):0,end=range&&range[2]?Math.min(Number(range[2]),wav.length-1):wav.length-1;
   return route.fulfill({status:range?206:200,contentType:'audio/wav',headers:{'Accept-Ranges':'bytes',...(range?{'Content-Range':`bytes ${start}-${end}/${wav.length}`}:{})},body:wav.subarray(start,end+1)});
  });
  await ready(page,`http://${variant}:5173`);
  await page.goto(`http://${variant}:5173/tests/reader-scroll.html`);
  await page.waitForFunction(()=>document.querySelectorAll('.reading-paragraph').length===5000).catch(async error=>{console.error((await page.locator('body').innerText()).slice(0,2000));throw error;});
  await page.waitForTimeout(1000);
  console.log('Loaded',variant,'5000 synthetic paragraphs');
  await page.evaluate(()=>{
   const main=document.querySelector('.section-main'),original=main.scrollTo;
   window.__probe={calls:[],longtasks:[],events:[]};
   main.scrollTo=function(o){window.__probe.calls.push({...o,before:main.scrollTop,target:Math.max(0,Math.min(o.top,main.scrollHeight-main.clientHeight)),at:performance.now()});return original.call(this,o);};
   new PerformanceObserver(list=>window.__probe.longtasks.push(...list.getEntries().map(e=>({at:e.startTime,duration:e.duration})))).observe({type:'longtask'});
   new PerformanceObserver(list=>window.__probe.events.push(...list.getEntries().filter(e=>e.name==='pointerdown').map(e=>({name:e.name,duration:e.duration,processing:e.processingEnd-e.processingStart})))).observe({type:'event',durationThreshold:16});
  });
  const cdp=await context.newCDPSession(page);
  const toggle=async on=>page.evaluate(on=>{const b=document.querySelector('button[aria-label="跟读"]');if((b.getAttribute('aria-pressed')==='true')!==on)b.click();},on);
  for(const cpu of [1,4]){
   await cdp.send('Emulation.setCPUThrottlingRate',{rate:cpu});
   const poll=await measure(page,async()=>{
    const before=await page.evaluate(()=>window.__reader.polls);
    await page.waitForFunction(n=>window.__reader.polls>=n+2,before,{timeout:10000});
   });
   results.push({variant,cpu,kind:'unchanged-polls',...poll});
   console.log(variant,'CPU',cpu,'unchanged polls body renders',poll.renders);
   if(variant==='web')assert.equal(poll.renders,0,'unchanged audio polls must not render the body');
   for(const enabled of [false,true]){
    await toggle(enabled);await page.waitForTimeout(300);
    await page.evaluate(()=>document.querySelector('.section-main').scrollTop=1800);
    await page.waitForTimeout(250);
    const start=await measure(page,()=>touch(page,cdp,true));
    results.push({variant,cpu,enabled,kind:'touch-start',...start});
    if(variant==='web')assert.equal(start.renders,0,'touch start must not render the body');
    await cdp.send('Input.dispatchTouchEvent',{type:'touchCancel',touchPoints:[]});
    const before=await page.locator('.section-main').evaluate(m=>m.scrollTop);
    const drag=await measure(page,()=>touch(page,cdp));
    results.push({variant,cpu,enabled,phase:'idle',kind:'native-drag',delta:drag.scroll-before,...drag});
    assert.ok(drag.scroll-before>350,'native touch must scroll');
    if(variant==='web')assert.equal(drag.calls.length,0,'manual touch must not write scrollTo');
   }
  }
  await cdp.send('Emulation.setCPUThrottlingRate',{rate:1});
  checkpoint('start native playback');
  await toggle(true);
  await page.evaluate(()=>window.__reader.player.start('b','s','a'));
  await page.waitForFunction(()=>window.__reader.player.state.phase==='playing'&&document.querySelector('.rl-body.on'));
  await page.evaluate(()=>window.__reader.player.pause());
  checkpoint('paused native drag');
  await page.waitForTimeout(500);
  for(const enabled of [false,true]){
   await toggle(enabled);await page.waitForTimeout(250);
   const before=await page.locator('.section-main').evaluate(m=>m.scrollTop);
   const paused=await measure(page,()=>touch(page,cdp));
   results.push({variant,enabled,phase:'paused',kind:'native-drag',delta:paused.scroll-before,...paused});
   assert.ok(paused.scroll-before>350,'paused native touch must scroll');
   if(variant==='web')assert.equal(paused.calls.length,0);
  }
  await toggle(true);
  checkpoint('resume and interrupt smooth follow');
  // Let native momentum settle, then resume through the real transport so its
  // existing intent guard can distinguish queued scroll from fresh input.
  await page.waitForTimeout(1600);
  await page.evaluate(()=>window.__reader.player.seek(61));
  await page.waitForTimeout(300);
  await page.evaluate(()=>window.__probe.calls=[]);
  await page.locator('.p0-capsule').getByRole('button',{name:'播放',exact:true}).click();
  await page.waitForFunction(()=>window.__reader.player.state.phase==='playing');
  // A genuine cue transition must request smooth follow; its first manual
  // move must interrupt it, and the rest of the gesture must not write again.
  await page.waitForFunction(()=>window.__probe.calls.some(c=>c.behavior==='smooth')).catch(async error=>{console.error('FOLLOW DIAGNOSTIC',await page.evaluate(()=>({calls:window.__probe.calls,phase:window.__reader.player.state.phase,position:window.__reader.player.state.position,status:document.querySelector('.rl-status')?.textContent,matching:!!document.querySelector('.rl-body.on')})));throw error;});
  await page.waitForFunction(()=>{const main=document.querySelector('.section-main'),command=window.__probe.calls.find(c=>c.behavior==='smooth');return Math.abs(main.scrollTop-command.before)>50&&Math.abs(command.target-main.scrollTop)>350;},{},{timeout:5000});
  const motion=await page.evaluate(()=>{const main=document.querySelector('.section-main'),command=window.__probe.calls.find(c=>c.behavior==='smooth');return {command,top:main.scrollTop};});
  assert.ok(Math.abs(motion.command.target-motion.command.before)>1000,'follow command must have real travel');
  assert.ok(Math.abs(motion.command.target-motion.top)>350,'follow must still be in flight');
  const interruptionStart=await page.locator('.section-main').evaluate(m=>m.scrollTop);
  const interrupt=await measure(page,()=>touch(page,cdp));
  // Measure native travel after the stop, separately from compositor travel
  // before the finger's first move.
  const stoppedAt=interrupt.calls.find(c=>c.behavior==='instant')?.before??interruptionStart;
  assert.ok(interrupt.scroll-stoppedAt>250,'interruption must preserve native drag travel');
  results.push({variant,kind:'interrupt-smooth-follow',motion,delta:interrupt.scroll-stoppedAt,...interrupt});
  if(variant==='web'){
   assert.equal(interrupt.calls.length,1,'only one stop, with no replacement follow');
   assert.equal(interrupt.calls.filter(c=>c.behavior==='instant').length,1,'stop actual smooth follow exactly once');
   assert.ok(await page.getByRole('button',{name:'回到朗读位置',exact:true}).count());
   const rejoinIndex=await page.evaluate(()=>{const t=document.querySelector('audio:not([data-preview-audio])').currentTime;return t>=90?60:t>=60?30:0;});
   await page.getByRole('button',{name:'回到朗读位置',exact:true}).click();
   await page.waitForTimeout(1800);
   const rejoined=await page.evaluate(index=>{const main=document.querySelector('.section-main'),p=main.querySelectorAll('p[data-start]')[index];return {index,focus:document.activeElement===p,error:Math.abs(p.getBoundingClientRect().top-main.getBoundingClientRect().top-main.clientHeight*.28)};},rejoinIndex);
   assert.ok(rejoined.focus);assert.ok(rejoined.error<=2);
   assert.equal(await page.getByRole('button',{name:'回到朗读位置',exact:true}).count(),0);
   await page.evaluate(()=>{window.__probe.calls=[];window.__reader.player.seek(89.3);});
   await page.waitForFunction(()=>window.__reader.player.state.position>=90,{},{timeout:6000});
   await page.waitForTimeout(1800);
   const continued=await page.evaluate(()=>{const main=document.querySelector('.section-main'),p=main.querySelectorAll('p[data-start]')[60];return {error:Math.abs(p.getBoundingClientRect().top-main.getBoundingClientRect().top-main.clientHeight*.28),calls:window.__probe.calls};});
   assert.ok(continued.error<=2,'natural next cue must continue following after rejoin');
   assert.ok(continued.calls.some(c=>c.behavior==='smooth'));
   results.push({variant,kind:'rejoin-and-natural-next-cue',rejoined,continued});
  }
  for(const enabled of [false,true]){
   // Enabling follow starts a real long-distance smooth scroll. Ordinary
   // gestures are measured after it settles; interruption is tested above.
   await toggle(enabled);await page.waitForTimeout(1800);
   const before=await page.locator('.section-main').evaluate(m=>m.scrollTop);
   const drag=await measure(page,()=>touch(page,cdp));
   results.push({variant,enabled,phase:'playing',kind:'native-drag',delta:drag.scroll-before,...drag});
   assert.ok(drag.scroll-before>350,'playing native touch must scroll');
   if(variant==='web')assert.equal(drag.calls.length,0);
  }
  for(const mode of ['aligned','clamped']){
   checkpoint(`zero-travel ${mode}`);
   await page.evaluate(()=>window.__reader.player.pause());
   await toggle(true);
   await page.setViewportSize({width:390,height:mode==='clamped'?2000:844});
   await page.evaluate(seconds=>window.__reader.player.seek(seconds),mode==='clamped'?0:61);
   await page.waitForFunction(seconds=>{const a=document.querySelector('audio:not([data-preview-audio])');return !a.seeking&&Math.abs(a.currentTime-seconds)<.5;},mode==='clamped'?0:61);
   await page.locator('.p0-capsule').getByRole('button',{name:'播放',exact:true}).click();
   await page.waitForTimeout(1800);
   await touch(page,cdp);
   await page.waitForTimeout(1200);
   // Use the actual rejoin control: place the current cue at its computed
   // target while held, then rejoin without requiring any physical travel.
   await page.waitForSelector('.rl-rejoin');
   const alignment=await page.evaluate(()=>{
    const main=document.querySelector('.section-main'),p=main.querySelector('p.rl-block');
    const raw=main.scrollTop+p.getBoundingClientRect().top-main.getBoundingClientRect().top-main.clientHeight*.28;
    return {raw,start:p.dataset.start,top:Math.max(0,Math.min(raw,main.scrollHeight-main.clientHeight))};
   });
   if(mode==='clamped')assert.ok(alignment.raw<0,'first cue target must be clamped');
   await page.locator('.section-main').evaluate((main,top)=>main.scrollTop=top,alignment.top);
   await page.waitForTimeout(300);
   await page.evaluate(()=>window.__probe.calls=[]);
   await page.getByRole('button',{name:'回到朗读位置',exact:true}).click();
   await page.waitForFunction(()=>window.__probe.calls.some(c=>c.behavior==='smooth'));
   const command=await page.evaluate(()=>window.__probe.calls.find(c=>c.behavior==='smooth'));
   assert.ok(Math.abs(command.target-command.before)<=1,`follow command must have zero physical travel: ${JSON.stringify({mode,alignment,command})}`);
   const before=await page.locator('.section-main').evaluate(m=>m.scrollTop);
   const drag=await measure(page,()=>touch(page,cdp));
   assert.ok(drag.scroll-before>350,'zero-travel follow must preserve native drag');
   if(variant==='web')assert.equal(drag.calls.length,0,'zero-travel smooth ownership must not cause a stop write');
   results.push({variant,kind:'zero-travel-follow',mode,alignment,command,delta:drag.scroll-before,...drag});
  }
  await page.setViewportSize({width:390,height:844});
  if(variant==='web'){
   await page.evaluate(()=>window.__reader.player.pause());
   await page.waitForTimeout(300);
   await page.locator('.reading-paragraph').nth(30).evaluate(p=>p.focus({preventScroll:true}));
   await page.keyboard.press('ArrowDown');
   assert.equal(await page.locator('.reading-paragraph').nth(31).evaluate(p=>p===document.activeElement),true);
   await page.keyboard.press('Enter');
   await page.waitForFunction(()=>window.__reader.player.state.phase==='playing');
   assert.equal(await page.locator('.reading-paragraph').nth(30).evaluate(p=>p===document.activeElement),true);
   const position=await page.evaluate(()=>window.__reader.player.state.position);
   assert.ok(position>=60&&position<63,'keyboard activation starts the selected chunk');
   results.push({variant,kind:'keyboard-paragraph-focus-and-activation',position});
  }
  await page.evaluate(()=>window.__reader.player.pause());
  await toggle(false);await page.waitForTimeout(1600);
  // Touch tap remains an activation; drag did not consume bookmark/selection.
  const tapPoint=await page.evaluate(()=>{
   const p=[...document.querySelectorAll('.reading-paragraph')].find(p=>{const r=p.getBoundingClientRect();return r.bottom>250&&r.top<600;}),r=p.getBoundingClientRect();
   return {x:220,y:Math.min(r.bottom-20,Math.max(100,r.top+20)),start:p.dataset.start};
  });
  await cdp.send('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{x:tapPoint.x,y:tapPoint.y}]});
  await cdp.send('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});
  await page.waitForTimeout(300);
  assert.equal(await page.locator('p[data-bookmark-active="true"]').getAttribute('data-start'),tapPoint.start);
  const expectedBookmark=await page.evaluate(()=>{
   const p=[...document.querySelectorAll('.reading-paragraph')].find(p=>{const r=p.getBoundingClientRect();return r.bottom>150&&r.top<650;});
   const node=p.querySelector('.reading-paragraph-text').firstChild,range=document.createRange();range.setStart(node,2);range.setEnd(node,6);window.getSelection().removeAllRanges();window.getSelection().addRange(range);
   return Number(p.dataset.start)+Array.from(node.textContent.slice(0,2)).length;
  });
  const selected=await page.evaluate(()=>window.getSelection().toString());assert.ok(selected);
  await page.getByRole('button',{name:'添加书签',exact:true}).click();
  await page.waitForFunction(()=>window.__reader.bookmarks.some(b=>b.id==='created'));
  const saved=await page.evaluate(()=>window.__reader.bookmarks.find(b=>b.id==='created'));
  assert.equal(saved.char_offset,expectedBookmark);
  assert.deepEqual(await page.evaluate(()=>window.__reader.bookmarkWrites.at(-1)),{section_id:'s',revision_id:'r',char_offset:expectedBookmark});
  assert.equal(saved.section_id,'s');assert.equal(saved.revision_id,'r');
  await page.keyboard.press('Escape');
  const expectedProgress=await page.evaluate(()=>{window.getSelection().removeAllRanges();const main=document.querySelector('.section-main');main.scrollTop+=800;const top=main.getBoundingClientRect().top,p=[...main.querySelectorAll('p[data-start]')].find(p=>p.getBoundingClientRect().bottom>top);return {count:window.__reader.progress.length,offset:Number(p.dataset.start)};});
  await page.waitForTimeout(2400);
  assert.ok(await page.evaluate(()=>window.__reader.progress.length)>expectedProgress.count,'new progress request required');
  const progress=await page.evaluate(()=>window.__reader.progress.at(-1));assert.equal(progress.char_offset,expectedProgress.offset);assert.equal(progress.revision_id,'r');assert.equal(progress.section_id,'s');assert.equal(progress.book_id,'b');
  results.push({variant,kind:'bookmark-selection-and-progress',selected,bookmark:saved.char_offset,progress});
  await page.screenshot({path:path.join(out,`${variant}-390.png`)});
  if(variant==='web'){
   await toggle(true);await page.waitForTimeout(250);
   await page.evaluate(offset=>window.__reader.jump(offset),saved.char_offset);
   await page.waitForTimeout(800);
   assert.equal(await page.locator('.reading-paragraph.reading-anchor').getAttribute('data-bookmark-active'),'true');
   assert.equal(await page.locator('.reading-paragraph.reading-anchor').evaluate(p=>p===document.activeElement),true);
   results.push({variant,kind:'bookmark-jump',passed:true});
   await page.evaluate(()=>window.__reader.fail=true);
   await page.waitForFunction(()=>document.querySelector('.section-main').textContent.includes('合成音频读取失败'),{},{timeout:5000});
   await page.evaluate(()=>window.__reader.fail=false);
   await page.waitForFunction(()=>!document.querySelector('.section-main').textContent.includes('合成音频读取失败'),{},{timeout:5000});
   results.push({variant,kind:'unchanged-audio-error-recovery',passed:true});
   // Visible audio changes still publish. A held old read cannot overwrite a
   // newer route's response, even when the resulting audio looks similar.
   await page.evaluate(()=>window.__reader.audio.active_jobs=[{id:'j',status:'running',voice_display_name:'静音',model_display_name:'合成模型',chunks_done:1,chunks_total:4}]);
   const changed=await measure(page,()=>page.waitForTimeout(3300));assert.ok(changed.renders>0);results.push({variant,kind:'changed-audio',...changed});
   await page.evaluate(()=>{window.__reader.hold=true;});
   await page.waitForFunction(()=>window.__reader.held.length>0,{},{timeout:5000});
   await page.evaluate(()=>{window.__reader.hold=false;window.__reader.audio.active_jobs=[];window.__reader.section('other');});
   await page.waitForSelector('.section-main[data-reader-path$="/other"]');
   await page.waitForTimeout(300);
   const before=await page.evaluate(()=>window.__bodyRenders);
   await page.evaluate(()=>window.__reader.held.splice(0).forEach(resolve=>resolve()));
   await page.waitForTimeout(250);
   assert.equal(await page.evaluate(()=>window.__bodyRenders),before,'late old audio must not publish');
   results.push({variant,kind:'late-audio-isolation',passed:true});

   // Mobile native document scroll + RenderLayer / SVG elimination verification.
   await page.goto(`http://${variant}:5173/tests/reader-scroll.html?documentScroll=1`);
   await page.waitForFunction(()=>document.querySelectorAll('.reading-paragraph').length===5000);
   await page.waitForTimeout(1000);
   const mobileAudit=await page.evaluate(()=>{
    const main=document.querySelector('.section-main');
    const ps=[...document.querySelectorAll('.reading-paragraph')];
    const inactive=ps.filter(p=>p.dataset.bookmarkActive!=='true'&&p.dataset.hasBookmark!=='true'&&!p.classList.contains('rl-block'));
    const inactiveStatic=inactive.every(p=>getComputedStyle(p).position==='static');
    const inactiveButtonsHidden=inactive.every(p=>{const b=p.querySelector(':scope > .ts-button');return b&&getComputedStyle(b).display==='none'&&!b.querySelector('svg');});
    return {overflowY:getComputedStyle(main).overflowY,inactiveCount:inactive.length,inactiveStatic,inactiveButtonsHidden,svgs:document.querySelectorAll('.p0-body svg').length};
   });
   assert.equal(mobileAudit.overflowY,'visible','mobile reader must use document scroll, not nested overflow');
   assert.ok(mobileAudit.inactiveCount>4900);
   assert.equal(mobileAudit.inactiveStatic,true,'inactive paragraphs must not create position:relative RenderLayers');
   assert.equal(mobileAudit.inactiveButtonsHidden,true,'inactive paragraph buttons must stay display:none without inline SVGs');
   assert.equal(mobileAudit.svgs,1,'only active paragraph renders bookmark SVG');
   await page.evaluate(()=>{
    window.__docScrollCalls=[];
    const origWinScrollTo=window.scrollTo.bind(window);
    window.scrollTo=function(...args){window.__docScrollCalls.push(args[0]);return origWinScrollTo(...args);};
    window.scrollTo(0,1800);
   });
   await page.waitForTimeout(250);
   await page.evaluate(()=>{window.__docScrollCalls=[];window.__bodyRenders=0;});
   const docBefore=await page.evaluate(()=>window.scrollY);
   await touch(page,cdp);
   const docAfter=await page.evaluate(()=>({y:window.scrollY,calls:window.__docScrollCalls.length,renders:window.__bodyRenders}));
   assert.ok(docAfter.y-docBefore>350,'native mobile document touch must scroll window');
   assert.equal(docAfter.calls,0,'manual mobile touch must not call window.scrollTo');
   assert.equal(docAfter.renders,0,'manual mobile touch must not re-render body');
   await toggle(true);
   await page.evaluate(()=>window.__reader.player.start('b','s','a'));
   await page.waitForFunction(()=>window.__reader.player.state.phase==='playing'&&document.querySelector('.rl-body.on'));
   await page.evaluate(()=>window.__reader.player.seek(61));
   await page.waitForTimeout(1600);
   const followedY=await page.evaluate(()=>window.scrollY);
   assert.ok(followedY>500,'follow must scroll document on mobile');
   await touch(page,cdp);
   assert.ok(await page.getByRole('button',{name:'回到朗读位置',exact:true}).count(),'manual drag in document mode must hold follow');
   await page.getByRole('button',{name:'回到朗读位置',exact:true}).click();
   await page.waitForTimeout(1600);
   assert.equal(await page.getByRole('button',{name:'回到朗读位置',exact:true}).count(),0);
   await page.evaluate(()=>window.__reader.player.pause());
   await toggle(false);
   const expectedDocProgress=await page.evaluate(()=>{
    window.scrollBy(0,800);
    const h=document.querySelector('#tools').getBoundingClientRect();
    const top=h.bottom>0&&h.top<=1?h.bottom:0;
    const p=[...document.querySelectorAll('.p0-body p[data-start]')].find(p=>p.getBoundingClientRect().bottom>top);
    return {count:window.__reader.progress.length,offset:Number(p.dataset.start)};
   });
   await page.waitForTimeout(2400);
   assert.ok(await page.evaluate(()=>window.__reader.progress.length)>expectedDocProgress.count);
   assert.equal(await page.evaluate(()=>window.__reader.progress.at(-1).char_offset),expectedDocProgress.offset);
   results.push({variant,kind:'mobile-document-scroll-and-render-layers',mobileAudit,docDelta:docAfter.y-docBefore,followedY});
  }
  assert.deepEqual(errors,[]);
  await context.close();
  activePage=null;
 }
 fs.writeFileSync(path.join(out,'results.json'),JSON.stringify({sourceHead:process.env.FE15_SOURCE_HEAD,sourceTree:process.env.FE15_SOURCE_TREE,engine:`Thorium ${browser.version()} Chromium/Blink, not WebKit`,viewport:'390x844 touch; clamped-edge case 390x2000',paragraphs:5000,results},null,2));
 console.log('FE-15 browser regression passed:',results.map(r=>({variant:r.variant,cpu:r.cpu,kind:r.kind,enabled:r.enabled,phase:r.phase,renders:r.renders,scrollTo:r.calls?.length,longtasks:r.longtasks?.length,delta:r.delta})));
 }catch(error){
  const diagnostic=activePage?await activePage.evaluate(()=>({phase:window.__reader?.player?.state?.phase,position:window.__reader?.player?.state?.position,playerError:window.__reader?.player?.state?.error,body:document.body.innerText.slice(0,2000),scroll:document.querySelector('.section-main')?.scrollTop,calls:window.__probe?.calls})).catch(()=>null):null;
  fs.writeFileSync(path.join(out,'failure.json'),JSON.stringify({variant:activeVariant,stage,error:String(error),diagnostic},null,2));
  await activePage?.screenshot({path:path.join(out,'failure.png')}).catch(()=>{});throw error;
 }finally{fs.writeFileSync(path.join(out,'partial-results.json'),JSON.stringify(results,null,2));await browser.close();}
})().catch(error=>{console.error(error);process.exitCode=1;});
