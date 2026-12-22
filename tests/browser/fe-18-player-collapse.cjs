const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core');
const {executablePath,compare}=require('./design-compare.cjs');
const {configurePreset,api,login,mock,generate,done,playing,origin,out}=require('./tts-09-support.cjs');
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});
 const context=await browser.newContext({viewport:{width:390,height:844},deviceScaleFactor:2,hasTouch:true,ignoreHTTPSErrors:true,colorScheme:'dark'});
 const page=await context.newPage(),checks=[],requests=[],manifest=[];
 const cdp=await context.newCDPSession(page);let touching=false;
 const save=()=>fs.writeFileSync(path.join(out,'checks.json'),JSON.stringify({source:process.env.SOURCE_SHA,browser:browser.version(),checks,requests},null,2));
 const log=(name,details={})=>{checks.push({name,details});console.log('PASS',name);save();};
 page.on('request',r=>{if(r.url().includes('/api/v1/'))requests.push({method:r.method(),url:r.url(),body:r.method()==='PUT'?r.postData():undefined});});
 const writes=()=>requests.filter(r=>r.method==='PUT'&&r.url.includes('/playback/progress')).length;
 const media=()=>page.locator('audio:not([data-preview-audio])');
 const slider=full=>page.locator(full?'.player-full [role=slider]':'.p0-capsule [role=slider]:visible');
 const rect=n=>n.evaluate(el=>{const r=el.getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height};});
 const down=async(full=false,fraction=.6)=>{const r=await rect(slider(full)),x=r.x+r.width*fraction,y=r.y+r.height/2;touching=page.viewportSize().width<1024;if(touching)await cdp.send('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{id:1,x,y}]});else{await page.mouse.move(x,y);await page.mouse.down();}return r;};
 const move=async(r,fraction)=>{const x=r.x+r.width*fraction,y=r.y+r.height/2;if(touching)await cdp.send('Input.dispatchTouchEvent',{type:'touchMove',touchPoints:[{id:1,x,y}]});else await page.mouse.move(x,y);};
 const up=async()=>{if(touching){await cdp.send('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});touching=false;}else await page.mouse.up();};
 const position=()=>media().evaluate(a=>a.currentTime);
  const bounded=async(promise,timeout=10000)=>{let timer;try{return await Promise.race([promise,new Promise((_,reject)=>{timer=setTimeout(()=>reject(Error(`Fixture stage exceeded ${timeout} ms`)),timeout);})]);}finally{clearTimeout(timer);}};
 try{
  await login(page);await page.locator('.library-toolbar').waitFor();
  await page.addInitScript(()=>{
   window.fe18Positions=[];window.fe18Actions={};
   window.addEventListener('pointerdown',e=>{window.fe18Pointer=e.pointerId;},true);
   const session=navigator.mediaSession;
   session.setPositionState=value=>{if(value)window.fe18Positions.push(value);};
   session.setActionHandler=(name,fn)=>{window.fe18Actions[name]=fn;};
   window.fe18Scroll=[];
   const scroll=window.scrollTo.bind(window);window.scrollTo=(...args)=>{window.fe18Scroll.push({kind:'command',args,at:performance.now(),y:scrollY});return scroll(...args);};
   for(const type of ['wheel','scroll'])window.addEventListener(type,e=>window.fe18Scroll.push({kind:type,at:performance.now(),y:scrollY,target:e.target?.className}));
  });
  await mock(page,'minimax',{seconds_per_char:.05});
  const provider=await api(page,'POST','/admin/tts/providers',{kind:'minimax',label:'合成来源',base_url:'http://mock-tts:8101',secret:'mock-key'});
  const models=await api(page,'GET',`/admin/tts/providers/${provider.id}/models`);
  const model=await configurePreset(page,models.items.find(m=>m.model_key==='speech-2.8-hd'),{voice_key:'Calm_Woman',warm:false});
  const book=await api(page,'POST','/books',{title:'退潮后的邮局',author:'示例作者'});
  const directory=await api(page,'POST',`/books/${book.id}/chapters`,{title:'第一章'},{'If-Match':'"1"'}),chapter=directory.chapters[0];
  const text=Array.from({length:130},(_,i)=>`${i+1}、窗外的风比傍晚更紧了，码头那边传来铁链碰撞的声音。她把信收进口袋，向灯塔走去。中😀Á。`).join('\n');
  const section=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'二、没有邮票的信',text},{'If-Match':`"${chapter.version}"`});
  const latest=await api(page,'GET',`/books/${book.id}`);
  await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'三、下一封信',text:'下一节没有音频。'},{'If-Match':`"${latest.chapters[0].version}"`});
  await done(page,(await generate(page,section,model)).id);
  const view=await api(page,'GET',`/sections/${section.id}/audio`),rid=view.effective_rendition_id;
  await api(page,'PUT','/playback/progress',{rendition_id:rid,position_ms:171000,duration_ms:view.items[0].duration_ms,completed:false,client_ts_ms:Date.now()});
  const url=`${origin}/books/${book.id}/chapters/${chapter.id}/sections/${section.id}`;
  const ready=async()=>{await page.locator('.p0-capsule button[aria-label="播放"]').waitFor();await page.waitForFunction(()=>document.querySelector('audio:not([data-preview-audio])')?.duration>0);};
  await page.goto(url);await ready();
  const follow=page.getByRole('button',{name:'跟读',exact:true});if(await follow.getAttribute('aria-pressed')!=='true')await follow.click();await page.getByText(/跟读位置停在高亮处|暂按段落块定位/).waitFor();
  const collapse=()=>page.getByRole('button',{name:'收起播放条',exact:true}),open=()=>page.getByRole('button',{name:'打开播放条',exact:true});
  const clearance=async(timeout=0)=>{
   await page.waitForFunction(()=>{
    const dock=document.querySelector('.p0-player'),main=document.querySelector('.section-main');
    const expected=dock.getBoundingClientRect().height+parseFloat(getComputedStyle(dock).bottom);
    return Math.abs(parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--dock-clearance'))-expected)<1&&Math.abs(parseFloat(getComputedStyle(main).paddingBottom)-expected-32)<1;
   },null,{timeout});
   return page.locator('.p0-player').evaluate(n=>({height:n.getBoundingClientRect().height,bottom:parseFloat(getComputedStyle(n).bottom),clearance:parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--dock-clearance'))}));
  };
  const held=async()=>{
   await page.bringToFront();const main=await rect(page.locator('.section-main'));
   await page.mouse.move(main.x+main.width/2,Math.max(200,main.y+200));await page.mouse.wheel(0,3500);
   await page.getByRole('button',{name:'回到朗读位置',exact:true}).waitFor();
  };
  const rejoin=async()=>{
   await page.getByRole('button',{name:'回到朗读位置',exact:true}).click();
   await page.waitForTimeout(1600);
   const geometry=await page.evaluate(()=>{const p=document.activeElement,r=p.getBoundingClientRect(),dock=document.querySelector('.p0-player').getBoundingClientRect(),main=document.querySelector('.section-main'),header=document.querySelector('.p0-header').getBoundingClientRect(),nested=['auto','scroll'].includes(getComputedStyle(main).overflowY);return {paragraph:p.matches('.rl-body p[data-start]'),top:r.top,dockTop:dock.top,viewportTop:nested?main.getBoundingClientRect().top:Math.max(0,header.top<=1?header.bottom:0)};});
   assert.equal(geometry.paragraph,true);assert.ok(geometry.top>=geometry.viewportTop-1&&geometry.top<geometry.dockTop-12,JSON.stringify(geometry));
   assert.equal(await page.locator('.rl-rejoin').count(),0,JSON.stringify(await page.evaluate(()=>({events:window.fe18Scroll.slice(-30),status:document.querySelector('.rl-status')?.textContent}))));return geometry;
  };
  const initial=writes();await collapse().click();assert.equal(await open().evaluate(n=>n===document.activeElement),true);
  assert.equal(await page.locator('.p0-capsule').count(),0);assert.equal(await media().evaluate(a=>a.paused),true);assert.equal(writes(),initial);
  await page.reload();await open().waitFor();assert.equal(await page.locator('.p0-capsule').count(),0);
  // Ready is released on route exit and mounted afresh on return.
  await page.evaluate(()=>{const a=document.createElement('a');a.href='/library';document.body.append(a);a.click();a.remove();});await page.locator('.library-toolbar').waitFor();
  assert.equal(await page.locator('.p0-player').count(),0);assert.equal(await page.evaluate(()=>document.documentElement.style.getPropertyValue('--dock-clearance')),'');
  await page.goto(url);await open().waitFor();await open().click();await ready();assert.equal(await collapse().evaluate(n=>n===document.activeElement),true);
  await page.reload();await ready();log('minimized-and-open-persist-across-reload-route-remount-with-focus-and-ready-zero-writes');
  await page.locator('.p0-capsule button[aria-label="播放"]').click();await playing(page);
  await page.waitForFunction(()=>typeof window.fe18Actions.seekto==='function'&&navigator.mediaSession.metadata);
  const identity=await media().evaluate(a=>{window.fe18Audio=a;return {src:a.currentSrc,time:a.currentTime,rate:a.playbackRate,metadata:navigator.mediaSession.metadata?.title,actions:Object.keys(window.fe18Actions).filter(k=>window.fe18Actions[k])};});
  const positionCalls=await page.evaluate(()=>window.fe18Positions.length);
  await collapse().focus();await page.keyboard.press('Enter');await page.waitForTimeout(800);
  assert.equal(await open().evaluate(n=>n===document.activeElement),true);
  await page.screenshot({path:path.join(out,'keyboard-collapse-focused.png')});
  assert.equal(await media().evaluate(a=>a===window.fe18Audio&&!a.paused),true);assert.ok(await position()>identity.time+.5);
  assert.deepEqual(await media().evaluate(a=>({src:a.currentSrc,rate:a.playbackRate,metadata:navigator.mediaSession.metadata?.title,actions:Object.keys(window.fe18Actions).filter(k=>window.fe18Actions[k])})),{src:identity.src,rate:identity.rate,metadata:identity.metadata,actions:identity.actions});
  assert.equal(await page.evaluate(()=>window.fe18Positions.length),positionCalls);
  await page.keyboard.press('Enter');assert.equal(await collapse().evaluate(n=>n===document.activeElement),true);await page.screenshot({path:path.join(out,'keyboard-open-focused.png')});log('keyboard-collapse-open-continues-same-audio-and-MediaSession');
  const reference=await context.newPage();
  for(const width of [390,1440])for(const theme of ['dark','light']){
   const viewport={width,height:width===390?844:900};await page.setViewportSize(viewport);await page.emulateMedia({colorScheme:theme});await page.evaluate(()=>document.fonts.ready);
   async function shot(state){
    await page.bringToFront();
    assert.equal(await media().evaluate(a=>!a.paused&&!a.ended&&!a.error),true,`${state} requires live playback`);
    assert.equal(await page.locator('.rl-rejoin').count(),state.endsWith('hold')?1:0,`${state} follow state`);
    await page.evaluate(()=>document.activeElement instanceof HTMLElement&&document.activeElement.blur());await page.mouse.move(0,0);
    const name=`fe18-${state}-${width}-${theme}`,actual=path.join(out,name+'-actual.png');await page.screenshot({path:actual});manifest.push({name,actual,design:`/design/p0-rebuild/design09/png/${name}.png`,viewport,theme,caption:'Approved stage=fe18, block-level reading; isolated implementation with synthetic content and native audio. Existing reader shell and previous/next controls retained.'});
    await reference.setViewportSize(viewport);await reference.emulateMedia({colorScheme:theme});await reference.goto(`http://references:8000/p0-rebuild/design09/player.html?stage=fe18&state=${state}`);await reference.evaluate(()=>document.fonts.ready);
    const selector=state.startsWith('minimized')?'.d9-mini':'.d9-capsule',expected=await rect(reference.locator(selector)),actualBox=await rect(page.locator(state.startsWith('minimized')?'.player-mini':'.p0-capsule'));
    assert.ok(Math.abs(expected.height-actualBox.height)<=2,JSON.stringify({state,width,expected,actualBox}));
    assert.ok(Math.abs(expected.width-actualBox.width)<=2,JSON.stringify({state,width,expected,actualBox}));
    if(state==='hold'){
     const expectedPill=await rect(reference.locator('#rejoin-row button')),actualPill=await rect(page.locator('.rl-rejoin'));
     assert.ok(Math.abs(expectedPill.width-actualPill.width)<=2&&Math.abs(expectedPill.height-actualPill.height)<=2,JSON.stringify({expectedPill,actualPill}));
    }
    if(state.startsWith('minimized')){
     const expectedButtons=await reference.locator('#minimized button:visible').evaluateAll(nodes=>nodes.map(n=>n.getBoundingClientRect().width));
     const actualButtons=await page.locator('.player-mini button').evaluateAll(nodes=>nodes.map(n=>n.getBoundingClientRect().width));
     assert.equal(expectedButtons.length,actualButtons.length);assert.ok(actualButtons.every((w,i)=>Math.abs(w-expectedButtons[i])<=2),JSON.stringify({expectedButtons,actualButtons}));
    }
    await page.bringToFront();
    log(`approved-fe18-${state}-${width}-${theme}`,{expected,actual:actualBox,clearance:await clearance()});
   }
   if(await page.locator('.rl-rejoin').count())await rejoin();
   await shot('playing');await held();await shot('hold');await collapse().click();await shot('minimized-hold');
   const group=await page.locator('.player-mini').evaluate(n=>[...n.children].map(b=>{const r=b.getBoundingClientRect();return {top:r.top,height:r.height,left:r.left,right:r.right};}));assert.equal(group[0].top,group[1].top);assert.ok(group.every(b=>b.height>=44));
   await rejoin();await shot('minimized');await open().click();
  }
  await reference.close();
  for(const width of [320,768,1024,1100]){
   await page.setViewportSize({width,height:width===320?568:1024});await held();await clearance();
   await collapse().click();await clearance();
   const buttons=await page.locator('.player-mini button').evaluateAll(nodes=>nodes.map(n=>{const r=n.getBoundingClientRect();return {top:r.top,left:r.left,right:r.right,height:r.height};}));
   assert.equal(buttons.length,2);assert.equal(buttons[0].top,buttons[1].top);assert.ok(buttons[0].left>=0&&buttons[1].right<=width);assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
   const minimizedRejoin=await rejoin();await open().click();await held();const fullRejoin=await rejoin();
   const geometry=await page.locator('.p0-capsule').evaluate(c=>{const r=c.getBoundingClientRect();return [...c.querySelectorAll('button,select,[role=slider]')].filter(n=>n.getClientRects().length).map(n=>{const b=n.getBoundingClientRect();return {label:n.getAttribute('aria-label'),inside:b.left>=r.left&&b.right<=r.right&&b.top>=r.top&&b.bottom<=r.bottom,hit:n.contains(document.elementFromPoint((b.left+b.right)/2,(b.top+b.bottom)/2))};});});
   assert.ok(geometry.every(c=>c.inside&&c.hit),JSON.stringify(geometry));
   log(`interactive-width-${width}-both-rejoin-focus-compact-controls`,{buttons,minimizedRejoin,fullRejoin});
  }
  await page.setViewportSize({width:390,height:844});
  const timings=await api(page,'GET',`/audio/${rid}/timings?format=stored-chunks-v1`);
  for(const minimized of [false,true]){
   if(minimized)await collapse().click();
   const target=timings.chunks[minimized?2:0].start_ms/1000+.1;
   await page.evaluate(target=>window.fe18Actions.seekto({seekTime:target}),target);
   await page.waitForFunction(()=>{const p=document.querySelector('.rl-body p.rl-block');if(!p)return false;const r=p.getBoundingClientRect(),d=document.querySelector('.p0-player').getBoundingClientRect();return r.top>=100&&r.top<d.top-12;});
   await page.waitForTimeout(1600);assert.equal(await page.locator('.rl-rejoin').count(),0);
   log(`block-follow-preserved-${minimized?'minimized':'open'}`,{target});
  }
  await open().click();
  // Unmount the live timeline during a captured pointer preview. A late release must not seek.
  const old=await position(),before=writes(),oldSlider=await slider().elementHandle();await down(false,.8);
  assert.equal(await page.locator('.ts-timeline-preview').count(),1);assert.equal(await oldSlider.evaluate(n=>n.hasPointerCapture(window.fe18Pointer)),true);
  await collapse().evaluate(n=>n.click());await open().waitFor();
  // End the physical touch without a compatibility click on the new Open
  // button beneath its old coordinates, then deliver the stale pointerup.
  await cdp.send('Input.dispatchTouchEvent',{type:'touchCancel',touchPoints:[]});touching=false;
  await oldSlider.evaluate(n=>n.dispatchEvent(new PointerEvent('pointerup',{pointerId:window.fe18Pointer,bubbles:true})));await page.waitForTimeout(200);
  assert.equal(await page.locator('.ts-timeline-preview').count(),0);assert.ok(await position()<old+2);assert.equal(writes(),before);await open().click();
  await down(false,.4);const target=Number(await slider().getAttribute('aria-valuenow'));await up();await page.waitForTimeout(200);assert.ok(Math.abs(await position()-target)<.5);assert.equal(writes(),before+1);log('collapse-cancels-captured-preview-no-commit-and-next-gesture-works');
  // Final paragraph is reachable above the whole group in both states.
  await page.locator('.p0-capsule button[aria-label="暂停"]').click();
  await page.waitForTimeout(1600); // Settle the preceding native seek/follow before measuring the endpoint.
  for(const minimized of [false,true]){
   if(minimized)await collapse().click();await clearance();
   await page.evaluate(()=>{const main=document.querySelector('.section-main');if(['auto','scroll'].includes(getComputedStyle(main).overflowY))main.scrollTop=main.scrollHeight;else window.scrollTo({top:document.documentElement.scrollHeight,behavior:'instant'});});await page.waitForTimeout(200);
   const final=await page.evaluate(()=>{const ps=document.querySelectorAll('.rl-body p[data-start]'),r=ps[ps.length-1].getBoundingClientRect(),d=document.querySelector('.p0-player').getBoundingClientRect(),main=document.querySelector('.section-main');return {top:r.top,bottom:r.bottom,dockTop:d.top,overflow:getComputedStyle(main).overflowY,windowY:scrollY,documentHeight:document.documentElement.scrollHeight,mainY:main.scrollTop,mainHeight:main.scrollHeight};});
   assert.ok(final.bottom<=final.dockTop-12&&final.top>=0,JSON.stringify({minimized,final,events:await page.evaluate(()=>({events:window.fe18Scroll.slice(-10),height:innerHeight,scrollHeight:document.scrollingElement.scrollHeight}))}));log(`last-paragraph-visible-${minimized?'minimized':'open'}`,final);
  }
  // A synthetic CSS inset checks the clearance calculation only; this is not physical iPhone evidence.
  const normal=await clearance();await page.addStyleTag({content:'.p0-player{bottom:56px!important}'});await page.evaluate(()=>window.dispatchEvent(new Event('resize')));const inset=await clearance();assert.equal(inset.clearance-normal.clearance,34);log('measured-bottom-offset-includes-emulated-inset',{normal,inset});
  await open().click();await page.locator('.p0-capsule button[aria-label="播放"]').click();await playing(page);await slider().focus();await page.keyboard.press('End');
  await page.locator('.player-waiting.missing').waitFor();const notice=await clearance();assert.ok(notice.height>112);await collapse().click();const hiddenNotice=await clearance();assert.equal(hiddenNotice.height,44);assert.equal(await page.locator('.p0-notice').count(),0);await open().click();await page.locator('.player-waiting.missing').waitFor();const restoredNotice=await clearance();assert.equal(notice.height,restoredNotice.height);await collapse().click();log('live-waiting-notice-observed-hidden-and-restored',{notice,hiddenNotice,restoredNotice});
  // An actual stored final cue with one short paragraph makes natural follow
  // clamp at the scroll limit; both native scrollers exercise the padding change.
  await mock(page,'minimax',{seconds_per_char:.1});
  const endProvider=await api(page,'POST','/admin/tts/providers',{kind:'minimax',label:'末段合成来源',base_url:'http://mock-tts:8101',secret:'mock-key',chunk_chars:100});
  const endModels=await api(page,'GET',`/admin/tts/providers/${endProvider.id}/models`),endModel=await configurePreset(page,endModels.items.find(m=>m.model_key==='speech-2.8-hd'),{voice_key:'Calm_Woman',warm:false});
  const endBook=await api(page,'POST','/books',{title:'末段避让示例作者',author:'示例作者'}),endDirectory=await api(page,'POST',`/books/${endBook.id}/chapters`,{title:'合成章'},{'If-Match':'"1"'}),endChapter=endDirectory.chapters[0];
  const endSection=await api(page,'POST',`/chapters/${endChapter.id}/sections`,{title:'最后一段',text:Array.from({length:30},()=> '正文。'.repeat(33)).join('\n')+'\n'+'最后一段。'.repeat(12)},{'If-Match':`"${endChapter.version}"`});
  await done(page,(await generate(page,endSection,endModel)).id);
  const endAudio=await api(page,'GET',`/sections/${endSection.id}/audio`),endTimings=await api(page,'GET',`/audio/${endAudio.effective_rendition_id}/timings?format=stored-chunks-v1`),finalCue=endTimings.chunks.at(-1);
  const endUrl=`${origin}/books/${endBook.id}/chapters/${endChapter.id}/sections/${endSection.id}`;
  for(const width of [390,1440]){
   // Open at the target width: resizing a playing final cue reuses the old
   // scroller/follow state and does not establish this collapse precondition.
   await page.setViewportSize({width,height:width===390?844:900});
   const endpointState=()=>page.evaluate(()=>{
    const m=document.querySelector('.section-main'),nested=!!m&&['auto','scroll'].includes(getComputedStyle(m).overflowY),a=document.querySelector('audio:not([data-preview-audio])'),last=document.querySelector('.rl-body p[data-start]:last-child');
    return {nested,top:nested?m.scrollTop:scrollY,max:nested?m.scrollHeight-m.clientHeight:document.scrollingElement.scrollHeight-innerHeight,time:a?.currentTime,readyState:a?.readyState,playing:!!a&&!a.paused&&!a.ended&&!a.error,seeking:a?.seeking,hold:!!document.querySelector('.rl-rejoin'),lastStart:Number(last?.dataset.start),lastActive:!!last?.matches('.rl-block')};
   });
   let seekCheckpoint,fixtureStage='navigation';
   try{
    await bounded(page.goto(endUrl,{timeout:15000}),16000);fixtureStage='metadata-ready';
    await page.locator('.p0-player').waitFor({timeout:10000});if(await open().count())await open().click({timeout:10000});
    // Metadata preload may remain at HAVE_METADATA until native Play.
    await page.locator('.p0-capsule button[aria-label="播放"]').waitFor({timeout:10000});
    await page.waitForFunction(()=>{const a=document.querySelector('audio:not([data-preview-audio])');return a?.duration>0&&a.readyState>=1&&!a.error;},null,{timeout:10000});
    await page.waitForFunction(()=>document.fonts.status==='loaded',null,{timeout:10000});await clearance(10000);
    fixtureStage='native-playing';await page.locator('.p0-capsule button[aria-label="播放"]').click({timeout:10000});
    await page.waitForFunction(()=>{const a=document.querySelector('audio:not([data-preview-audio])');return a?.readyState>=2&&!a.paused&&!a.ended&&!a.error&&typeof window.fe18Actions.seekto==='function';},null,{timeout:10000});
    fixtureStage='penultimate-cue';
    // Restored progress can already be in the last cue; establish a real cue
    // transition using the same native Media Session path as the final seek.
    const previousCue=endTimings.chunks.at(-2);
    await bounded(page.evaluate(t=>window.fe18Actions.seekto({seekTime:t}),previousCue.start_ms/1000+.1));
    await page.waitForFunction(cue=>{const a=document.querySelector('audio:not([data-preview-audio])');return a?.readyState>=2&&!a.paused&&!a.ended&&!a.error&&!a.seeking&&a.currentTime*1000>=cue.start_ms&&a.currentTime*1000<cue.end_ms&&!document.querySelector('.rl-rejoin');},previousCue,{timeout:5000});
    await page.waitForTimeout(850);
    fixtureStage='seek-report';
    // Observe the real seek report before attributing later PUTs to collapse.
    const [seekReport]=await Promise.all([
     page.waitForResponse(response=>{
      const request=response.request();if(request.method()!=='PUT'||!response.url().endsWith('/playback/progress'))return false;
      const value=request.postDataJSON();return value.rendition_id===endAudio.effective_rendition_id&&value.position_ms===finalCue.start_ms+200&&value.completed===false;
     },{timeout:10000}),
     bounded(page.evaluate(t=>window.fe18Actions.seekto({seekTime:t}),finalCue.start_ms/1000+.2)),
    ]);
    assert.ok(seekReport.ok(),`final cue seek report: ${seekReport.status()}`);seekCheckpoint=seekReport.request().postDataJSON();
    fixtureStage='final-cue-scroll-limit';
    await page.waitForTimeout(1700); // Preserve the native smooth-follow settling period.
    await page.waitForFunction(cue=>{
     const m=document.querySelector('.section-main'),nested=['auto','scroll'].includes(getComputedStyle(m).overflowY),a=document.querySelector('audio:not([data-preview-audio])'),last=document.querySelector('.rl-body p[data-start]:last-child'),top=nested?m.scrollTop:scrollY,max=nested?m.scrollHeight-m.clientHeight:document.scrollingElement.scrollHeight-innerHeight;
     return a?.readyState>=2&&!a.paused&&!a.ended&&!a.error&&!a.seeking&&a.currentTime*1000>=cue.start_ms&&a.currentTime*1000<cue.end_ms&&Number(last?.dataset.start)===cue.start_char&&last?.matches('.rl-block')&&!document.querySelector('.rl-rejoin')&&max>0&&Math.abs(top-max)<=1;
    },finalCue,{timeout:5000});
   }catch(error){
    const diagnostic={width,fixtureStage,finalCue,error:error.stack||String(error)},failurePath=path.join(out,`final-cue-fixture-${width}-failure.json`);
    fs.writeFileSync(failurePath,JSON.stringify(diagnostic,null,2));
    const [state,events]=await Promise.allSettled([bounded(endpointState(),1000),bounded(page.evaluate(()=>window.fe18Scroll?.slice(-30)),1000)]);
    for(const [name,result] of [['state',state],['events',events]])diagnostic[name]=result.status==='fulfilled'?result.value:{diagnosticError:String(result.reason)};
    fs.writeFileSync(failurePath,JSON.stringify(diagnostic,null,2));throw error;
   }
   const beforeEndpoint=await bounded(endpointState());assert.equal(beforeEndpoint.nested,width===1440);
   await page.screenshot({path:path.join(out,`final-cue-${width}-open.png`)});
   const endpointWrites=writes(),endpointPosition=await position();
   const scrollState=()=>page.evaluate(()=>{const m=document.querySelector('.section-main'),nested=['auto','scroll'].includes(getComputedStyle(m).overflowY);return {nested,top:nested?m.scrollTop:scrollY,max:nested?m.scrollHeight-m.clientHeight:document.scrollingElement.scrollHeight-innerHeight};});
   const beforeClamp=await scrollState();assert.ok(beforeClamp.max>0&&Math.abs(beforeClamp.top-beforeClamp.max)<=1,JSON.stringify({width,finalCue,beforeClamp}));
   assert.equal(await page.locator('.rl-rejoin').count(),0);assert.ok(await position()>=finalCue.start_ms/1000&&await position()<finalCue.end_ms/1000);
   await collapse().click();await clearance();await page.waitForTimeout(250);const afterClamp=await scrollState();assert.ok(afterClamp.top<beforeClamp.top-30);assert.equal(await page.locator('.rl-rejoin').count(),0);
   await open().click();await clearance();await page.waitForTimeout(250);assert.equal(await page.locator('.rl-rejoin').count(),0);
   await collapse().click();await clearance();assert.equal(await media().evaluate(a=>!a.paused),true);
   const collapsedEndpoint=await endpointState();assert.equal(collapsedEndpoint.hold,false);assert.equal(collapsedEndpoint.lastActive,true);
   assert.ok(collapsedEndpoint.time*1000>=finalCue.start_ms&&collapsedEndpoint.time*1000<finalCue.end_ms,JSON.stringify(collapsedEndpoint));
   assert.ok(collapsedEndpoint.time>=endpointPosition&&collapsedEndpoint.time<endpointPosition+2,JSON.stringify({endpointPosition,collapsedEndpoint}));const endpointWritesAfter=writes();assert.equal(endpointWritesAfter,endpointWrites);
   await page.screenshot({path:path.join(out,`final-cue-${width}-minimized.png`)});
   fs.writeFileSync(path.join(out,`final-cue-${width}.json`),JSON.stringify({width,finalCue,seekCheckpoint,beforeEndpoint,collapsedEndpoint,endpointWrites,endpointWritesAfter},null,2));
   const point=await page.evaluate(()=>{const m=document.querySelector('.section-main').getBoundingClientRect(),d=document.querySelector('.p0-player').getBoundingClientRect();const x=m.left+45,y=d.top+22;return {x,y,reader:!!document.elementFromPoint(x,y)?.closest('.section-main'),dock:!!document.elementFromPoint(x,y)?.closest('.p0-player')};});
   assert.equal(point.reader,true);assert.equal(point.dock,false);await page.mouse.move(point.x,point.y);const beforeWheel=await scrollState();
   if(width===390){await cdp.send('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{id:1,x:point.x,y:600}]});for(const y of [640,680,720]){await cdp.send('Input.dispatchTouchEvent',{type:'touchMove',touchPoints:[{id:1,x:point.x,y}]});await page.waitForTimeout(20);}await cdp.send('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});}else await page.mouse.wheel(0,-180);
   await page.getByRole('button',{name:'回到朗读位置',exact:true}).waitFor();await page.waitForTimeout(250);const afterWheel=await scrollState();assert.ok(afterWheel.top<beforeWheel.top-50);
   // Pause through the installed Media Session action, exposing only Open.
   await page.evaluate(()=>window.fe18Actions.pause());await page.waitForFunction(()=>document.querySelector('audio:not([data-preview-audio])').paused);await page.waitForFunction(()=>!document.querySelector('.rl-rejoin'));
   await page.waitForTimeout(1600); // Native touch momentum must settle before positioning an exact glyph.
   await page.evaluate(()=>{
    const m=document.querySelector('.section-main'),ps=document.querySelectorAll('.rl-body p[data-start]'),p=ps[ps.length-1],text=document.createTreeWalker(p.querySelector('.reading-paragraph-text')||p,NodeFilter.SHOW_TEXT).nextNode(),r=document.createRange();r.setStart(text,0);r.setEnd(text,1);const b=r.getBoundingClientRect(),d=document.querySelector('.p0-player').getBoundingClientRect(),delta=b.top+b.height/2-(d.top+22);
    if(['auto','scroll'].includes(getComputedStyle(m).overflowY))m.scrollTop+=delta;else window.scrollTo({top:scrollY+delta,behavior:'instant'});
   });await page.waitForTimeout(200);
   const glyph=await page.evaluate(()=>{const ps=document.querySelectorAll('.rl-body p[data-start]'),p=ps[ps.length-1],text=document.createTreeWalker(p.querySelector('.reading-paragraph-text')||p,NodeFilter.SHOW_TEXT).nextNode(),range=document.createRange();range.setStart(text,0);range.setEnd(text,1);const r=range.getBoundingClientRect(),x=r.left+r.width/2,y=r.top+r.height/2;return {x,y,reader:p.contains(document.elementFromPoint(x,y))};});
   assert.equal(glyph.reader,true,JSON.stringify(glyph));await page.mouse.click(glyph.x,glyph.y);await page.getByRole('button',{name:'从所在块开头播放',exact:true}).waitFor();await page.keyboard.press('Escape');
   const pill=await rect(open());assert.equal(await open().evaluate(n=>{const r=n.getBoundingClientRect();return n.contains(document.elementFromPoint(r.left+r.width/2,r.top+r.height/2));}),true);
   await page.screenshot({path:path.join(out,`exposed-reader-${width}.png`)});log(`playing-final-cue-clamp-input-and-exposed-text-${width}`,{finalCue,seekCheckpoint,beforeEndpoint,collapsedEndpoint,endpointWrites,endpointWritesAfter,beforeClamp,afterClamp,beforeWheel,afterWheel,point,glyph,pill});
  }
  // Browser storage remains readable, while writes fail with an older value.
  await page.evaluate(()=>{localStorage.setItem('taleshelf:player-minimized','true');Storage.prototype.setItem=function(){throw new DOMException('quota','QuotaExceededError');};});
  await open().click();assert.equal(await collapse().count(),1);
  await media().evaluate(a=>{window.fe18UnmountedAudio=a;window.fe18RuntimeToken='same-runtime';});
  await page.evaluate(()=>{const a=document.createElement('a');a.href='/library';document.body.append(a);a.click();a.remove();});await page.locator('.library-toolbar').waitFor();
  await page.getByRole('button',{name:'退出登录',exact:true}).click();await page.getByLabel('用户名',{exact:true}).waitFor();assert.equal(await page.evaluate(()=>window.fe18UnmountedAudio.isConnected),false);
  await page.getByLabel('用户名',{exact:true}).fill('admin');await page.getByLabel('密码',{exact:true}).fill('synthetic-admin-password');await page.getByRole('button',{name:'登录',exact:true}).click();await page.locator('.library-toolbar').waitFor();
  await page.evaluate(url=>{const a=document.createElement('a');a.href=url;document.body.append(a);a.click();a.remove();},url);await collapse().waitFor();log('readable-stale-storage-failed-write-keeps-latest-session-choice');
  assert.equal(await page.evaluate(()=>window.fe18RuntimeToken),'same-runtime');assert.equal(await media().evaluate(a=>a===window.fe18UnmountedAudio),false);log('failed-storage-preference-survives-actual-provider-unmount-and-remount');
  fs.writeFileSync(path.join(out,'manifest.json'),JSON.stringify(manifest,null,2));await compare(browser,manifest);log('exact-stage-reference-side-by-side-pairs',{count:manifest.length});
  fs.writeFileSync(path.join(out,'report.md'),`FE-18 在 Linux 容器中的 Thorium 检查通过。checks.json 和 manifest.json 记录了 stage=fe18 下的 16 组状态、窗口和主题对照，以及 320 像素与平板尺寸的交互结果。尚未验证 iPhone 真机安全区和 Safari。\n`);
 }catch(error){save();fs.writeFileSync(path.join(out,'failure.txt'),error.stack||String(error));await bounded(page.screenshot({path:path.join(out,'failure.png')}),2000).catch(()=>{});throw error;}
 finally{await context.close();await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
