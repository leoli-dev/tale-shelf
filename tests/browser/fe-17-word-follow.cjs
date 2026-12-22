// Deterministic alignment, production reader/player, actual native silent WAV.
// This proves geometry/clock behavior, not real-provider listening or iOS.
const {chromium}=require('playwright-core');
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {executablePath,compare}=require('./design-compare.cjs');
const out=process.env.EVIDENCE_DIR,origin=process.env.FE17_ORIGIN||'http://taleshelf-fe17-vite:5173';
const checks=[],manifest=[];
const wav=Buffer.alloc(44+180*8000,128);
wav.write('RIFF');wav.writeUInt32LE(wav.length-8,4);wav.write('WAVEfmt ',8);wav.writeUInt32LE(16,16);wav.writeUInt16LE(1,20);wav.writeUInt16LE(1,22);wav.writeUInt32LE(8000,24);wav.writeUInt32LE(8000,28);wav.writeUInt16LE(1,32);wav.writeUInt16LE(8,34);wav.write('data',36);wav.writeUInt32LE(wav.length-44,40);
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage','--autoplay-policy=no-user-gesture-required']});
 const context=await browser.newContext({viewport:{width:390,height:844},hasTouch:true,deviceScaleFactor:2});
 const page=await context.newPage(),errors=[];
 const save=()=>fs.writeFileSync(path.join(out,'checks.json'),JSON.stringify({browser:browser.version(),checks,errors},null,2));
 const log=(name,details={})=>{checks.push({name,details});console.log('PASS',name);save();};
 page.on('pageerror',e=>errors.push(String(e)));page.setDefaultTimeout(15000);
 await page.route('**/src/features/reading/ReadAlong.tsx',async route=>{const r=await route.fetch(),s=await r.text();assert.match(s,/const player = usePlayer\(\)/);await route.fulfill({response:r,body:s.replace('const player = usePlayer()','window.__bodyRenders = (window.__bodyRenders || 0) + 1; const player = usePlayer()')});});
 await page.route('**/api/v1/audio/a/file',route=>{const match=/^bytes=(\d+)-(\d*)$/.exec(route.request().headers().range||''),start=match?+match[1]:0,end=match&&match[2]?Math.min(+match[2],wav.length-1):wav.length-1;return route.fulfill({status:match?206:200,contentType:'audio/wav',headers:{'Accept-Ranges':'bytes',...(match?{'Content-Range':`bytes ${start}-${end}/${wav.length}`}:{})},body:wav.subarray(start,end+1)});});
 const media=()=>page.locator('audio:not([data-preview-audio])');
 const settle=async()=>{await page.evaluate(async()=>{await document.fonts.load('18px "Noto Serif SC"');await document.fonts.ready;});await page.waitForTimeout(150);};
 const seek=async t=>{await page.evaluate(t=>window.__reader.player.seek(t),t);await page.waitForFunction(t=>{const a=document.querySelector('audio:not([data-preview-audio])');return !a.seeking&&Math.abs(a.currentTime-t)<.3;},t);await page.waitForTimeout(80);};
 const geometry=()=>page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>{
  const f=window.__reader,a=document.querySelector('audio:not([data-preview-audio])'),word=[...f.words].reverse().find(w=>w.start+f.shift<=a.currentTime),highlight=CSS.highlights.get('taleshelf-current'),ranges=highlight?[...highlight]:[],r=ranges[0]?.getBoundingClientRect(),main=document.querySelector('.section-main'),v=main.getBoundingClientRect(),nested=['auto','scroll'].includes(getComputedStyle(main).overflowY),visual=window.visualViewport,top=Math.max(nested?v.top:Math.max(0,document.querySelector('#tools').getBoundingClientRect().bottom),visual?.offsetTop||0),bottom=Math.min(nested?v.bottom:innerHeight,visual?(visual.offsetTop+visual.height):Infinity,document.querySelector('.p0-player').getBoundingClientRect().top-12),newline=word?f.text.indexOf('\n',word.range[0]):-1;
  resolve({time:a.currentTime,raw:word?f.text.slice(...word.range):'',expected:word?f.text.slice(word.range[0],Math.min(word.range[1],newline<0?f.text.length:newline)):'',actual:ranges[0]?.toString()||'',count:ranges.length,top:r?.top,bottom:r?.bottom,center:r?r.top+r.height/2:null,areaTop:top,areaBottom:bottom,elements:document.querySelector('.rl-body').querySelectorAll('*').length,status:document.querySelector('.rl-status').textContent});
 })));
 const verify=async(center=false)=>{const g=await geometry();assert.equal(g.actual,g.expected,JSON.stringify(g));assert.equal(g.count,1);if(center){const middle=(g.areaTop+g.areaBottom)/2;assert.ok(Math.abs(g.center-middle)<Math.max(4,(g.areaBottom-g.areaTop)*.2),JSON.stringify(g));}return g;};
 const native=()=>page.evaluate(()=>{const a=document.querySelector('audio:not([data-preview-audio])');return {phase:window.__reader.player.state.phase,paused:a.paused,time:a.currentTime,currentSrc:a.currentSrc,sameSource:a.currentSrc===window.fe17Source,sameElement:a===window.fe17Media};});
 const play=async()=>{await page.locator('.p0-capsule button[aria-label="播放"]').click();await page.waitForFunction(()=>{const a=document.querySelector('audio:not([data-preview-audio])');return window.__reader.player.state.phase==='playing'&&!a.paused&&a.readyState>=2;});};
 const wheelSamples=[];
 const hold=async()=>{const before=await native();wheelSamples.push(before);fs.writeFileSync(path.join(out,'native-before-wheel.json'),JSON.stringify(wheelSamples,null,2));assert.equal(before.paused,false,JSON.stringify(before));assert.equal(before.phase,'playing');assert.equal(before.sameSource,true);assert.equal(before.sameElement,true);const box=await page.locator('.section-main').boundingBox();await page.mouse.move(box.x+box.width/2,350);await page.mouse.wheel(0,500);await page.getByRole('button',{name:'回到朗读位置',exact:true}).waitFor();};
 const rejoinTraces=[];
 const rejoin=async()=>{
  await page.evaluate(()=>{window.fe17RejoinTrace=[];window.fe17Settled=null;const sample=event=>{const a=document.querySelector('audio:not([data-preview-audio])'),range=[...(CSS.highlights.get('taleshelf-current')||[])][0],r=range?.getBoundingClientRect(),m=document.querySelector('.section-main'),nested=['auto','scroll'].includes(getComputedStyle(m).overflowY);window.fe17RejoinTrace.push({event,at:performance.now(),time:a.currentTime,paused:a.paused,word:range?.toString(),rect:r?{top:r.top,bottom:r.bottom,center:r.top+r.height/2}:null,scroll:nested?m.scrollTop:scrollY,target:window.fe17Command?.top,behavior:window.fe17Command?.behavior});};window.fe17RejoinSample=sample;sample('request');window.fe17RejoinTimer=setInterval(()=>sample('native-settlement'),20);});
  await page.getByRole('button',{name:'回到朗读位置',exact:true}).click();
  await page.waitForFunction(()=>{const r=[...(CSS.highlights.get('taleshelf-current')||[])][0]?.getBoundingClientRect(),m=document.querySelector('.section-main'),v=m.getBoundingClientRect(),nested=['auto','scroll'].includes(getComputedStyle(m).overflowY),visual=visualViewport,top=Math.max(nested?v.top:56,visual?.offsetTop||0),bottom=Math.min(nested?v.bottom:innerHeight,visual?visual.offsetTop+visual.height:Infinity,document.querySelector('.p0-player').getBoundingClientRect().top-12);if(!r||r.top<top+(bottom-top)*.3||r.bottom>top+(bottom-top)*.7)return false;const value=nested?m.scrollTop:scrollY,prior=window.fe17Settled;window.fe17Settled={value,at:performance.now()};return prior&&Math.abs(prior.value-value)<1&&performance.now()-prior.at>=12;},null,{timeout:4000});
  const result=await verify(true);const trace=await page.evaluate(()=>{clearInterval(window.fe17RejoinTimer);window.fe17RejoinSample('settled');return window.fe17RejoinTrace;});rejoinTraces.push({viewport:page.viewportSize(),result,trace});fs.writeFileSync(path.join(out,'rejoin-native-timelines.json'),JSON.stringify(rejoinTraces,null,2));return result;
 };
 const load=async (width,edge)=>{
  await page.setViewportSize({width,height:width===390?844:900});
  await page.goto(origin+'/tests/reader-scroll.html?words&paragraphs=90&documentScroll'+(edge?'&edge='+edge:''));
  await page.waitForFunction(()=>window.__reader?.player.state.phase==='ready'&&document.querySelector('audio:not([data-preview-audio])').duration>0);
  const toggle=page.getByRole('button',{name:'跟读',exact:true});if(await toggle.getAttribute('aria-pressed')!=='true')await toggle.click();
  await page.getByText(/按字定位/).waitFor();await settle();
  await page.evaluate(()=>{window.fe17Media=document.querySelector('audio:not([data-preview-audio])');window.fe17Source=window.fe17Media.currentSrc;});
  await page.evaluate(()=>{const wrap=(target)=>{const write=target.scrollTo.bind(target);target.scrollTo=o=>{window.fe17Command=o;window.fe17RejoinSample?.('command');return write(o);};};wrap(window);wrap(document.querySelector('.section-main'));});
 };
 try{
  for(let n=0;n<50;n++){try{if((await page.request.get(origin)).ok())break;}catch{}await page.waitForTimeout(300);}
  for(const edge of ['window-split','no-map']){
   await load(390,edge);await seek(0);
   const first=await page.evaluate(()=>{const range=[...(CSS.highlights.get('taleshelf-current')||[])][0];return {raw:window.__reader.words[0].range,actual:range?.toString(),legacy:window.__reader.legacyReads};});
   assert.ok(first.actual?.isWellFormed());assert.equal(first.legacy,0);if(edge==='window-split'){assert.deepEqual(first.raw,[0,4000]);assert.equal(first.actual.length,3999);}else assert.equal(first.actual,'甲。');
   await seek(1.05);assert.equal((await geometry()).actual,edge==='window-split'?'丙':'乙');
   await page.evaluate(()=>window.__reader.player.pause());const p=page.locator('.rl-body p[data-start]').first();await p.scrollIntoViewIfNeeded();await p.focus();await page.keyboard.press('Enter');assert.ok((await media().evaluate(a=>a.currentTime))<.4);log('actual-worker-edge-'+edge,first);
  }
  await load(390);
  assert.equal(await media().evaluate(a=>a.paused),true);
  assert.equal(await page.evaluate(()=>window.__reader.progress.length),0);
  const ready=await verify();assert.equal(ready.actual,'第');log('ready-highlights-without-playing-or-progress-write',ready);
  const gap=await page.evaluate(()=>{window.__reader.shift=.5;return window.__reader.timingPolls;});await page.waitForFunction(n=>window.__reader.timingPolls>n,gap);await page.waitForFunction(()=>!CSS.highlights.has('taleshelf-current'));assert.match(await page.locator('.rl-status').innerText(),/已就位，未播放/);assert.match(await page.locator('.rl-status').innerText(),/按字定位/);assert.equal(await page.evaluate(()=>window.__reader.progress.length),0);log('before-first-word-ready-has-no-invented-range-or-unavailable-copy');
  const restore=await page.evaluate(()=>{window.__reader.shift=0;return window.__reader.timingPolls;});await page.waitForFunction(n=>window.__reader.timingPolls>n,restore);await page.waitForFunction(()=>CSS.highlights.has('taleshelf-current'));
  const nodeCount=ready.elements;
  await page.getByRole('button',{name:'跟读',exact:true}).click();assert.equal(await page.locator('.rl-body *').count(),nodeCount);
  await page.getByRole('button',{name:'跟读',exact:true}).click();await page.getByText(/按字定位/).waitFor();assert.equal(await page.locator('.rl-body *').count(),nodeCount);log('reader-element-count-equals-follow-disabled');
  for(const token of ['😀','Á']){
   const target=await page.evaluate(token=>{const f=window.__reader,w=f.words.find(w=>f.text.slice(...w.range).includes(token));return w.start+.001;},token);await seek(target);assert.ok((await verify()).actual.includes(token));
  }
  const boundary=await page.evaluate(()=>window.__reader.words.find(w=>window.__reader.text.slice(...w.range).includes('\n  ')).start+.001);await seek(boundary);const projected=await verify();assert.match(projected.raw,/\n  /);assert.doesNotMatch(projected.actual,/\n/);log('actual-worker-punctuation-newline-indent-range-projects-to-owner',projected);
  await seek(0);log('native-clock-UTF16-emoji-and-combining-ranges');
  await play();
  // Freeze publication of timeupdate only: native media continues and rAF owns
  // word changes. No React render should occur at the synthetic word cadence.
  await page.evaluate(()=>{window.fe17Stop=e=>e.stopImmediatePropagation();document.querySelector('audio:not([data-preview-audio])').addEventListener('timeupdate',window.fe17Stop,true);});
  await hold();await page.waitForTimeout(300);await page.evaluate(()=>{window.__bodyRenders=0;window.fe17Mutations=0;window.fe17OtherMutations=0;window.fe17Observer=new MutationObserver(list=>{for(const m of list){if(m.type==='attributes'&&m.attributeName==='data-rl-current')window.fe17Mutations++;else window.fe17OtherMutations++;}});window.fe17Observer.observe(document.querySelector('.rl-body'),{childList:true,subtree:true,attributes:true});});
  const before=await page.evaluate(()=>({polls:window.__reader.timingPolls,word:CSS.highlights.get('taleshelf-current').values().next().value.toString(),nodes:document.querySelector('.rl-body').querySelectorAll('*').length}));
  await page.evaluate(()=>{setTimeout(window.__reader.refresh,2000);setTimeout(window.__reader.refresh,4000);});
  await page.waitForTimeout(6500);const after=await page.evaluate(()=>({polls:window.__reader.timingPolls,renders:window.__bodyRenders,mutations:window.fe17Mutations,otherMutations:window.fe17OtherMutations,nodes:document.querySelector('.rl-body').querySelectorAll('*').length,word:CSS.highlights.get('taleshelf-current').values().next().value.toString()}));
  assert.ok(after.polls>=before.polls+2);assert.equal(after.renders,0);assert.equal(after.otherMutations,0);assert.equal(after.nodes,before.nodes);assert.notEqual(after.word,before.word);log('word-cadence-and-unchanged-polls-have-zero-reader-renders-and-DOM-mutations',{before,after});
  await page.evaluate(()=>{window.fe17Observer.disconnect();document.querySelector('audio:not([data-preview-audio])').removeEventListener('timeupdate',window.fe17Stop,true);});
  await rejoin();
  await page.evaluate(()=>window.__reader.preferences({font_size:14,line_height:1.4}));await settle();await seek(50);await hold();await rejoin();
  await require('./fe-17-motion.cjs')({page,load,play,seek,settle,log,out});
  for(const width of [390,768,1440]){
   await load(width);await play();
   for(const font of [14,18,32])for(const line of [1.4,2.4]){
   await page.setViewportSize({width,height:width===390?844:900});await page.evaluate(({font,line})=>{if(innerWidth>=768)window.scrollTo({top:0,behavior:'instant'});window.__reader.preferences({font_family:'serif',font_size:font,line_height:line});},{font,line});await settle();
   await seek(50);await page.waitForTimeout(800);
   if(width===1440&&font===32&&line===2.4){await page.emulateMedia({reducedMotion:'reduce'});await hold();await page.evaluate(()=>new Promise(resolve=>{document.querySelector('.rl-rejoin').click();requestAnimationFrame(()=>{window.__reader.player.pause();resolve();});}));const exact=await verify(true);assert.ok(Math.abs(exact.center-(exact.areaTop+exact.areaBottom)/2)<2,JSON.stringify(exact));log('large-type-exact-clock-instant-rejoin-paused-after-center',exact);await page.emulateMedia({reducedMotion:'no-preference'});await play();}
   await hold();const g=await rejoin();
   const color=await page.evaluate(()=>{const p=document.querySelector('.reading-paragraph-text'),style=getComputedStyle(p,'::highlight(taleshelf-current)');const rule=[...document.styleSheets].flatMap(s=>[...s.cssRules]).find(r=>r.selectorText==='::highlight(taleshelf-current)');return {color:style.color,background:style.backgroundColor,rule:rule.style.cssText,font:getComputedStyle(p).fontFamily,activeParagraphs:document.querySelectorAll('.rl-body p[data-rl-current="true"]').length};});
   assert.match(color.rule,/background-color:\s*var\(--read-along-word-bg\)/);assert.match(color.rule,/color:\s*var\(--read-along-word-ink\)/);assert.notEqual(color.background,'rgba(0, 0, 0, 0)');assert.match(color.font,/Noto Serif SC/);assert.equal(await page.locator('.rl-block').count(),0);assert.equal(color.activeParagraphs,1);
   log(`native-range-band-rejoin-${width}-${font}-${line}`,{...g,color});
   }
  }
  for(const width of [390,1440]){
   await load(width);await play();
   for(const theme of ['dark','light']){
   await page.setViewportSize({width,height:width===390?844:900});await page.evaluate(theme=>window.__reader.preferences({theme,font_size:18,line_height:1.8}),theme);await settle();assert.equal(await page.evaluate(()=>document.documentElement.dataset.theme),theme);await seek(50);await hold();await rejoin();
   async function shot(state){await settle();const g=await verify();assert.ok(g.top>=g.areaTop&&g.bottom<=g.areaBottom,JSON.stringify(g));const name=`fe17-${state}-${width}-${theme}`,actual=path.join(out,name+'-actual.png');await page.screenshot({path:actual});manifest.push({name,actual,design:`/design/p0-rebuild/design09/png/${state}-${width}-${theme}.png`,viewport:page.viewportSize(),theme,caption:'Approved complete DESIGN-09 versus deterministic UTF-16 alignment and real native silent audio; synthetic clock/geometry proof only.'});}
   await shot('playing');await page.mouse.move(width/2,350);await page.mouse.wheel(0,40);await page.getByRole('button',{name:'回到朗读位置',exact:true}).waitFor();await shot('hold');await page.getByRole('button',{name:'收起播放条',exact:true}).click();await shot('minimized-hold');await rejoin();await page.getByRole('button',{name:'打开播放条',exact:true}).click();
   await page.evaluate(()=>window.__reader.player.pause());await shot('paused');await page.evaluate(()=>window.__reader.player.play());
   }
  }
  // All fallback payloads remain usable and automatically return to words.
  for(const mode of ['chunk','missing','malformed','truncated','wrong-id','wrong-section','wrong-revision','wrong-current']){
   const before=await page.evaluate(mode=>{window.__reader.mode=mode;window.__reader.status='failed';return window.__reader.timingPolls;},mode);
   await page.waitForFunction(n=>window.__reader.timingPolls>n,before);await page.locator('.rl-block').first().waitFor();assert.equal(await page.evaluate(()=>CSS.highlights.has('taleshelf-current')),false);assert.match(await page.locator('.rl-status').innerText(),/跟读字幕暂不可用/);assert.equal(await page.locator('.rl-status .p0-chip.ok').count(),0);assert.equal(await media().evaluate(a=>a.paused),false);log('authorized-block-fallback-'+mode);
  }
  for(const status of ['running','failed','done']){
   const before=await page.evaluate(status=>{window.__reader.mode='word';window.__reader.status=status;window.__reader.shift+=.05;return window.__reader.timingPolls;},status);
   await page.waitForFunction(n=>window.__reader.timingPolls>n,before);await page.waitForFunction(()=>CSS.highlights.has('taleshelf-current'));await verify();assert.equal(await page.locator('.rl-block').count(),0);log('last-good-words-current-attempt-'+status,{copy:await page.locator('.rl-status').innerText()});
  }
  await hold();const generation=await page.evaluate(()=>{window.__reader.shift+=.8;return window.__reader.timingPolls;});await page.waitForFunction(n=>window.__reader.timingPolls>n,generation);log('held-rejoin-uses-replaced-live-word-generation',await rejoin());
  const layout=await page.locator('.rl-body').evaluate(n=>n.getBoundingClientRect().height);await page.evaluate(()=>{Object.defineProperty(visualViewport,'height',{value:500,configurable:true});visualViewport.dispatchEvent(new Event('resize'));});await page.waitForTimeout(1000);await hold();const visual=await rejoin();assert.equal(await page.locator('.rl-body').evaluate(n=>n.getBoundingClientRect().height),layout);assert.ok(visual.bottom<=500);log('visual-viewport-only-resize-recenters-without-reader-resize',visual);await page.evaluate(()=>{delete visualViewport.height;visualViewport.dispatchEvent(new Event('resize'));});
  // Genuine rendition-menu force/retry runs on the normal product route,
  // which supplies the desktop audio sidebar portal missing in this fixture.
  await media().evaluate(a=>a.dataset.rendition='wrong-source');await page.waitForFunction(()=>!CSS.highlights.has('taleshelf-current'));await media().evaluate(a=>a.dataset.rendition='a');await page.waitForFunction(()=>CSS.highlights.has('taleshelf-current'));log('source-identity-change-during-animation-frame-clears-highlight');
  await page.evaluate(()=>{window.fe17Highlight=window.Highlight;window.Highlight=undefined;window.__reader.preferences({font_size:19});});await page.locator('.rl-block').first().waitFor();assert.equal(await page.evaluate(()=>CSS.highlights.has('taleshelf-current')),false);assert.equal(await media().evaluate(a=>a.paused),false);log('missing-custom-highlight-API-retains-usable-block-playback');
  await page.evaluate(()=>{window.Highlight=window.fe17Highlight;window.__reader.preferences({font_size:18});});await page.waitForFunction(()=>CSS.highlights.has('taleshelf-current'));
  // A real paragraph action seeks its first word, never a fraction of a block.
  await page.evaluate(()=>window.__reader.player.pause());const p=page.locator('.rl-body p[data-start]').nth(15);await p.scrollIntoViewIfNeeded();await p.focus();await page.keyboard.press('Enter');await page.waitForTimeout(120);
  const seekResult=await page.evaluate(()=>{const p=document.querySelectorAll('.rl-body p[data-start]')[15],start=Number(p.dataset.start),text=window.__reader.text,offset=Array.from(text).slice(0,start).join('').length,word=window.__reader.words.find(w=>w.range[0]>=offset);return {time:document.querySelector('audio:not([data-preview-audio])').currentTime,expected:word.start+window.__reader.shift};});assert.ok(Math.abs(seekResult.time-seekResult.expected)<.4,JSON.stringify(seekResult));log('paragraph-play-seeks-first-word',seekResult);
  await page.emulateMedia({reducedMotion:'reduce'});await hold();log('reduced-motion-rejoin-focus',await rejoin());
  await load(390);await play();await seek(50);await page.waitForTimeout(500);
  const cdp=await context.newCDPSession(page);await cdp.send('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{id:1,x:200,y:450}]});for(const y of [410,370,330]){await cdp.send('Input.dispatchTouchEvent',{type:'touchMove',touchPoints:[{id:1,x:200,y}]});await page.waitForTimeout(25);}await cdp.send('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});await page.getByRole('button',{name:'回到朗读位置',exact:true}).waitFor();await page.waitForTimeout(500);log('genuine-touch-interruption-and-rejoin',await rejoin());
  await page.evaluate(()=>window.__reader.player.pause());
  assert.deepEqual(errors,[]);fs.writeFileSync(path.join(out,'manifest.json'),JSON.stringify(manifest,null,2));
  // The approved reference filenames are state-prefixed; no stage=fe18 capture
  // is used as a word-level reference.
  if(process.env.DESIGN_PAIRS!=='0')await compare(browser,manifest);
  log('completed-word-follow-matrix',{pairs:manifest.length});
 }catch(error){save();fs.writeFileSync(path.join(out,'failure.txt'),error.stack||String(error));fs.writeFileSync(path.join(out,'failure-native.json'),JSON.stringify(await native().catch(()=>null),null,2));await page.screenshot({path:path.join(out,'failure.png')}).catch(()=>{});throw error;}
 finally{await context.close();await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
