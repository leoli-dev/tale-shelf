const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core');
const {executablePath,compare}=require('./design-compare.cjs');
const {configurePreset,api,login,mock,generate,done,playing,origin,out}=require('./tts-09-support.cjs');
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});
 const context=await browser.newContext({viewport:{width:390,height:844},deviceScaleFactor:2,hasTouch:true,ignoreHTTPSErrors:true,colorScheme:'dark'});
 const page=await context.newPage(),checks=[],requests=[],manifest=[],nativeEvents=[];
 const cdp=await context.newCDPSession(page);let touching=false;
 const save=()=>fs.writeFileSync(path.join(out,'checks.json'),JSON.stringify({source:process.env.SOURCE_SHA,browser:browser.version(),checks,requests,nativeEvents},null,2));
 const log=(name,details={})=>{checks.push({name,details});console.log('PASS',name);save();};
 page.on('request',r=>{if(r.url().includes('/api/v1/'))requests.push({at:Date.now(),method:r.method(),url:r.url(),body:r.method()==='PUT'?r.postData():undefined});});
 const writes=()=>requests.filter(r=>r.method==='PUT'&&r.url.includes('/playback/progress')).length;
 const media=()=>page.locator('audio:not([data-preview-audio])');
 const slider=full=>page.locator(full?'.player-full [role=slider]':'.p0-capsule [role=slider]:visible');
 const rect=n=>n.evaluate(el=>{const r=el.getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height};});
 const down=async(full=false,fraction=.6)=>{const r=await rect(slider(full)),x=r.x+r.width*fraction,y=r.y+r.height/2;touching=page.viewportSize().width<1024;if(touching)await cdp.send('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{id:1,x,y}]});else{await page.mouse.move(x,y);await page.mouse.down();}return r;};
 const move=async(r,fraction)=>{const x=r.x+r.width*fraction,y=r.y+r.height/2;if(touching)await cdp.send('Input.dispatchTouchEvent',{type:'touchMove',touchPoints:[{id:1,x,y}]});else await page.mouse.move(x,y);};
 const up=async()=>{if(touching){await cdp.send('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});touching=false;}else await page.mouse.up();};
 const position=()=>media().evaluate(a=>a.currentTime);
 try{
  await page.exposeFunction('fe19NativeEvent',value=>nativeEvents.push(value));
  await login(page);await page.locator('.library-toolbar').waitFor();
  await page.addInitScript(()=>{
   for(const name of ['loadedmetadata','play','playing','pause','seeking','seeked','timeupdate','ended','pointerdown','pointerup','pointercancel','visibilitychange','pagehide'])document.addEventListener(name,event=>{const a=document.querySelector('audio:not([data-preview-audio])');if(!a)return;window.fe19NativeEvent({at:performance.timeOrigin+performance.now(),event:name,time:a.currentTime,paused:a.paused,seeking:a.seeking,ended:a.ended,ready:a.readyState,source:a.currentSrc,target:event.target?.getAttribute?.('aria-label')||event.target?.className||'',visibility:document.visibilityState});},true);
   window.fe19Positions=[];window.fe19Actions={};
   window.addEventListener('pointerdown',e=>{window.fe19Pointer=e.pointerId;},true);
   const session=navigator.mediaSession;
   session.setPositionState=value=>{if(value)window.fe19Positions.push(value);};
   session.setActionHandler=(name,fn)=>{window.fe19Actions[name]=fn;};
  });
  await mock(page,'minimax',{seconds_per_char:.05});
  const provider=await api(page,'POST','/admin/tts/providers',{kind:'minimax',label:'合成来源',base_url:'http://mock-tts:8101',secret:'mock-key'});
  const models=await api(page,'GET',`/admin/tts/providers/${provider.id}/models`);
  const model=await configurePreset(page,models.items.find(m=>m.model_key==='speech-2.8-hd'),{voice_key:'Calm_Woman',warm:false});
  const book=await api(page,'POST','/books',{title:'退潮后的邮局',author:'示例作者'});
  const directory=await api(page,'POST',`/books/${book.id}/chapters`,{title:'第一章'},{'If-Match':'"1"'}),chapter=directory.chapters[0];
  const text=Array.from({length:130},(_,i)=>`${i+1}、窗外的风比傍晚更紧了，码头那边传来铁链碰撞的声音。她把信收进口袋，向灯塔走去。中😀Á。`).join('\n');
  const section=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'二、没有邮票的信',text},{'If-Match':`"${chapter.version}"`});
  await done(page,(await generate(page,section,model)).id);
  const view=await api(page,'GET',`/sections/${section.id}/audio`),rid=view.effective_rendition_id;
  await api(page,'PUT','/playback/progress',{rendition_id:rid,position_ms:171000,duration_ms:view.items[0].duration_ms,completed:false,client_ts_ms:Date.now()});
  const url=`${origin}/books/${book.id}/chapters/${chapter.id}/sections/${section.id}`;
  const ready=async()=>{await page.locator('.p0-capsule button[aria-label="播放"]').waitFor();await page.waitForFunction(()=>document.querySelector('audio:not([data-preview-audio])')?.duration>0);};
  await page.goto(url);await ready();
  const follow=page.getByRole('button',{name:'跟读',exact:true});if(await follow.getAttribute('aria-pressed')!=='true')await follow.click();await page.getByText(/跟读位置停在高亮处|暂按段落块定位/).waitFor();
  const initial=writes();await page.waitForTimeout(1200);assert.equal(writes(),initial);assert.deepEqual(await page.evaluate(()=>window.fe19Positions),[]);assert.equal(await page.evaluate(()=>Object.values(window.fe19Actions).some(v=>typeof v==='function')),false);assert.equal(await page.evaluate(()=>navigator.mediaSession.metadata),null);assert.equal(await media().evaluate(a=>a.paused),true);
  await slider().click({position:{x:30,y:22}});assert.equal(writes(),initial);assert.deepEqual(await page.evaluate(()=>window.fe19Positions),[]);log('ready-track-seek-does-not-write-or-install-MediaSession');
  await page.reload();await ready();
  // Measure the stage-specific approved geometry in a separate reference page.
  const reference=await context.newPage();
  for(const width of [320,390,768,1440]){
   const viewport={width,height:width===320?568:width===390?844:width===768?1024:900};await page.setViewportSize(viewport);await reference.setViewportSize(viewport);
   await reference.goto('http://references:8000/p0-rebuild/design09/player.html?stage=fe19&state=ready');await reference.evaluate(()=>document.fonts.ready);
   const expected=await reference.locator('.d9-capsule').evaluate(n=>({width:n.getBoundingClientRect().width,height:n.getBoundingClientRect().height}));
   const actual=await rect(page.locator('.p0-capsule'));assert.ok(Math.abs(actual.width-expected.width)<=2,JSON.stringify({width,expected,actual}));assert.ok(Math.abs(actual.height-expected.height)<=2,JSON.stringify({width,expected,actual}));
   assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
   if(width<1024){
    const hit=await rect(slider()),buttons=await page.locator('.p0-capsule button:visible').evaluateAll(nodes=>nodes.map(n=>{const r=n.getBoundingClientRect();return {bottom:r.bottom,left:r.left,right:r.right};}));
    assert.equal(hit.height,44);assert.ok(buttons.every(b=>b.bottom<=hit.y));
    const track=await slider().evaluate(n=>({height:getComputedStyle(n,'::before').height,top:getComputedStyle(n,'::before').top}));assert.equal(track.height,'3px');assert.equal(track.top,'38px');
   }
   log(`approved-fe19-geometry-${width}`,{expected,actual});
  }
  await reference.close();
  for(const width of [1024,1100]){
   await page.setViewportSize({width,height:900});
   const geometry=await page.locator('.p0-capsule').evaluate(c=>{
    const box=n=>{const r=n.getBoundingClientRect();return {left:r.left,right:r.right,top:r.top,bottom:r.bottom,width:r.width,height:r.height};},capsule=box(c);
    return {capsule,title:box(c.querySelector('.title')),controls:[...c.querySelectorAll('a,button,select,[role=slider]')].filter(n=>n.getClientRects().length).map(n=>{const r=box(n);return {...r,label:n.getAttribute('aria-label'),inside:r.left>=capsule.left&&r.right<=capsule.right&&r.top>=capsule.top&&r.bottom<=capsule.bottom,hit:n.contains(document.elementFromPoint((r.left+r.right)/2,(r.top+r.bottom)/2))};})};
   });
   assert.ok(geometry.title.width>=140,JSON.stringify(geometry));assert.ok(geometry.controls.every(c=>c.inside&&c.hit),JSON.stringify(geometry));
   await page.locator('.p0-capsule .player-expand').click();await page.locator('.player-full[open]').waitFor();await page.keyboard.press('Escape');
   await page.screenshot({path:path.join(out,`narrow-reader-${width}.png`)});log(`narrow-reader-contained-usable-title-${width}`,geometry);
  }
  for(const width of [390,1440])for(const theme of ['dark','light']){
   const viewport={width,height:width===390?844:900};await page.setViewportSize(viewport);await page.emulateMedia({colorScheme:theme});await page.reload();await ready();await page.evaluate(()=>document.fonts.ready);
   async function shot(state){const name=`fe19-${state}-${width}-${theme}`,actual=path.join(out,name+'-actual.png');await page.screenshot({path:actual});manifest.push({name,actual,design:`/design/p0-rebuild/design09/png/${name}.png`,viewport,theme,caption:'Approved stage=fe19 / isolated implementation; synthetic text, cover, duration and voice data differ. Existing previous/next section controls are retained.'});}
   await shot('ready');
   // The first native tick after a fresh Ready->Play is a legitimate checkpoint.
   // Await its actual acknowledgement before taking the drag's no-write baseline;
   // a screenshot can otherwise finish a few ms before that tick and count it as
   // a drag write before the pointer has even gone down.
   const playAt=await page.evaluate(()=>Date.now());
   const firstCheckpoint=page.waitForResponse(response=>{if(response.request().method()!=='PUT'||!response.url().endsWith('/playback/progress'))return false;try{return response.request().postDataJSON().client_ts_ms>=playAt;}catch{return false;}});
   await page.locator('.p0-capsule button[aria-label="播放"]').click();await playing(page);const acknowledged=await firstCheckpoint;assert.equal(acknowledged.ok(),true);nativeEvents.push({at:Date.now(),event:'initial-native-checkpoint-acknowledged',width,theme,checkpoint:acknowledged.request().postDataJSON()});await shot('playing');
   const before=writes();nativeEvents.push({at:Date.now(),event:'drag-write-baseline',width,theme,writes:before});const r=await down(false,.2);await move(r,.6);const preview=Number(await slider().getAttribute('aria-valuenow'));
   await page.waitForTimeout(1200);assert.equal(Number(await slider().getAttribute('aria-valuenow')),preview);assert.equal(writes(),before);await shot('drag');
   await up();await page.waitForTimeout(250);assert.ok(Math.abs(await position()-preview)<.5);assert.equal(writes(),before+1);
   log(`drag-ignores-timeupdate-single-seek-${width}-${theme}`,{preview,actual:await position()});
   await page.locator('.p0-capsule .player-expand').click();await page.locator('.player-full[open]').waitFor();
   const fullBefore=writes();await down(true,.6);const fullPreview=Number(await slider(true).getAttribute('aria-valuenow'));await shot('expanded-drag');
   await page.keyboard.press('Escape');await page.locator('.player-full').waitFor({state:'detached'});await up();await page.waitForTimeout(150);assert.equal(writes(),fullBefore);
   assert.equal(await page.locator('.p0-capsule .player-expand').evaluate(n=>document.activeElement===n),true);
   await page.locator('.player-expand').click();await down(true,.4);const target=Number(await slider(true).getAttribute('aria-valuenow'));await up();await page.waitForTimeout(200);assert.ok(Math.abs(await position()-target)<.5);assert.equal(writes(),fullBefore+1);await page.getByRole('button',{name:'收起播放器',exact:true}).click();
   log(`native-Sheet-Escape-drag-release-then-fresh-drag-${width}-${theme}`,{canceledPreview:fullPreview,target});
  }
  await page.setViewportSize({width:390,height:844});await page.locator('.p0-capsule button[aria-label="暂停"]').click();
  await page.waitForTimeout(300);
  // Canceled pointer capture, layout replacement and late pointerup cannot seek.
  for(const kind of ['pointercancel','lostpointercapture','resize','rendition']){
   const before=writes(),old=await position();await down();
   if(kind==='resize')await page.setViewportSize({width:400,height:844});
   else if(kind==='rendition'){
    await page.evaluate(()=>document.querySelector('.p0-capsule .player-expand').click());await page.locator('.player-full[open]').waitFor();await page.locator('.player-versions button').first().click();await page.waitForTimeout(500);if(await page.locator('.player-full button[aria-label="暂停"]').count())await page.locator('.player-full button[aria-label="暂停"]').click();await page.waitForTimeout(300);await page.getByRole('button',{name:'收起播放器',exact:true}).click();
   }else await slider().dispatchEvent(kind,{pointerId:await page.evaluate(()=>window.fe19Pointer)});
   const releaseWrites=writes(),releasePosition=await position();await up();await page.waitForTimeout(200);
   assert.equal(writes(),releaseWrites,kind+' late release');assert.ok(Math.abs(await position()-releasePosition)<.1,kind+' late release clock');
   if(kind!=='rendition'){assert.ok(Math.abs(await position()-old)<.1);assert.equal(writes(),before);}
   assert.equal(await page.locator('.ts-timeline-preview').count(),0);await page.setViewportSize({width:390,height:844});log(`gesture-cancel-${kind}`);
  }
  for(const kind of ['pointercancel','lostpointercapture']){
   const before=writes();await down(false,.4);const preview=await slider().getAttribute('aria-valuenow');
   await slider().dispatchEvent(kind,{pointerId:99});assert.equal(await slider().getAttribute('aria-valuenow'),preview);assert.equal(await page.locator('.ts-timeline-preview').count(),1);
   await slider().dispatchEvent(kind,{pointerId:await page.evaluate(()=>window.fe19Pointer)});await up();assert.equal(await page.locator('.ts-timeline-preview').count(),0);assert.equal(writes(),before);log(`only-owning-pointer-cancels-${kind}`);
  }
  if(await page.locator('.p0-capsule button[aria-label="暂停"]').count())await page.locator('.p0-capsule button[aria-label="暂停"]').click();
  const keyboardBefore=writes();await slider().focus();const start=await position();
  for(let i=0;i<5;i++)await page.keyboard.press('ArrowRight');await page.waitForTimeout(400);assert.ok(Math.abs(await position()-start-25)<.1);assert.equal(writes(),keyboardBefore+1);assert.match(await slider().getAttribute('aria-valuetext'),/\d+:\d+ \/ \d+:\d+/);log('slider-5-second-keyboard-repeat-one-PUT');
  await page.getByRole('button',{name:'阅读设置',exact:true}).click();const font=page.getByLabel('正文字号（像素）',{exact:true});await font.waitFor();assert.equal(await font.getAttribute('type'),'range');const fontBefore=await font.inputValue();await font.focus();await page.keyboard.press('ArrowRight');assert.equal(Number(await font.inputValue()),Number(fontBefore)+1);log('ReaderSettings-retains-native-range-continuous-key-input');await page.keyboard.press('Escape');
  // Controlled no-event fastSeek: recovery must follow the real native clock.
  await page.locator('.p0-capsule button[aria-label="播放"]').click();await playing(page);await page.waitForFunction(()=>typeof window.fe19Actions.seekto==='function');
  const fastBefore=writes();await media().evaluate(a=>{a.fastSeek=()=>{};window.fe19Actions.seekto({seekTime:40,fastSeek:true});});
  await page.waitForTimeout(1800);assert.ok(Math.abs(Number(await slider().getAttribute('aria-valuenow'))-await position())<.5);assert.ok(writes()>fastBefore);
  const recovered=JSON.parse(requests.filter(r=>r.method==='PUT'&&r.url.includes('/playback/progress')).at(-1).body);assert.notEqual(recovered.position_ms,40000);
  await page.locator('.p0-capsule button[aria-label="暂停"]').click();await page.waitForTimeout(150);assert.ok(writes()>=fastBefore+2);log('missing-fastSeek-settlement-recovers-native-clock-and-pause-report',{recovered,clock:await position()});
  const lateBefore=writes(),oldClock=await position();
  await media().evaluate(a=>{
   // Thorium lacks fastSeek. Hold a native-seeking flag across the watchdog,
   // then invoke the real native time setter and real seeked event afterwards.
   Object.defineProperty(a,'seeking',{configurable:true,get:()=>window.fe19LateSeeking});
   a.fastSeek=t=>{window.fe19LateSeeking=true;setTimeout(()=>{delete a.seeking;a.currentTime=t-.2;},1900);};
   window.fe19Actions.seekto({seekTime:40,fastSeek:true});
  });
  await page.waitForTimeout(1650);assert.equal(writes(),lateBefore);assert.ok(Math.abs(await position()-oldClock)<.1);assert.ok(Math.abs(Number(await slider().getAttribute('aria-valuenow'))-oldClock)<.1);
  await page.waitForTimeout(500);const late=requests.filter(r=>r.method==='PUT'&&r.url.includes('/playback/progress')).slice(lateBefore).map(r=>JSON.parse(r.body));assert.equal(late.length,1);assert.equal(late[0].position_ms,39800);log('still-seeking-timeout-defers-checkpoint-until-late-native-settlement',{oldClock,late});
  await page.locator('.p0-capsule button[aria-label="播放"]').click();await playing(page);await page.waitForTimeout(150);
  await media().evaluate(a=>{window.fe19Terminal=[];for(const type of ['seeking','seeked','pause','ended'])a.addEventListener(type,()=>window.fe19Terminal.push({type,time:a.currentTime}));});
  const endBefore=writes();await slider().focus();await page.keyboard.press('End');await page.waitForTimeout(700);
  const terminal=requests.filter(r=>r.method==='PUT'&&r.url.includes('/playback/progress')).slice(endBefore).map(r=>JSON.parse(r.body));assert.equal(terminal.length,1);assert.equal(terminal[0].completed,true);assert.equal(terminal[0].position_ms,Math.round(await media().evaluate(a=>a.duration)*1000));log('playing-End-single-completed-checkpoint',{terminal,events:await page.evaluate(()=>window.fe19Terminal)});
  await page.reload();await ready();await page.getByText(/跟读位置停在高亮处|暂按段落块定位/).waitFor();
  const readyWrites=writes();assert.ok(await page.locator('.rl-body p.rl-block').count());await page.waitForTimeout(500);assert.equal(writes(),readyWrites);
  const timings=await api(page,'GET',`/audio/${rid}/timings?format=stored-chunks-v1`),cue=timings.chunks[1];assert.ok(cue);
  const offsets=await page.locator('.rl-body p[data-start]').evaluateAll(nodes=>nodes.map(n=>Number(n.dataset.start))),offset=offsets.find(n=>n>=cue.start_char&&n<cue.end_char);assert.ok(offset!==undefined);
  const paragraph=page.locator(`.rl-body p[data-start="${offset}"]`);await paragraph.scrollIntoViewIfNeeded();await paragraph.tap();await page.getByRole('button',{name:'从所在块开头播放',exact:true}).tap();await playing(page);assert.ok(Math.abs(await position()-cue.start_ms/1000)<.5);log('FE16-ready-paragraph-still-starts-from-stored-block-boundary',{target:cue.start_ms/1000,actual:await position()});
  await page.reload();await ready();const cleanupWrites=writes();await page.evaluate(()=>{const a=document.createElement('a');a.href='/library';document.body.append(a);a.click();a.remove();});await page.locator('.library-toolbar').waitFor();assert.equal(await page.locator('.p0-player').count(),0);assert.equal(writes(),cleanupWrites);log('FE16-unplayed-ready-cleanup-zero-writes');
  fs.writeFileSync(path.join(out,'manifest.json'),JSON.stringify(manifest,null,2));await compare(browser,manifest);log('exact-stage-reference-side-by-side-pairs',{count:manifest.length});
  fs.writeFileSync(path.join(out,'report.md'),`FE-19 在 Linux 容器中的 Thorium 检查通过。checks.json 和 manifest.json 记录了面板取消、延迟跳转、布局尺寸及 16 组窗口、主题和状态对照。iPhone Safari、锁屏与控制中心跳转、实际听感、耳机及车载控制均需真机验证。\n`);
 }catch(error){save();await page.screenshot({path:path.join(out,'failure.png')}).catch(()=>{});fs.writeFileSync(path.join(out,'failure.txt'),error.stack);throw error;}
 finally{await context.close();await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
