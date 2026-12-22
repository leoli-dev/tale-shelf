const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core');
const {executablePath,compare}=require('./design-compare.cjs');
const {configurePreset,api,login,mock,generate,done,playing,origin,out}=require('./tts-09-support.cjs');
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});
 const context=await browser.newContext({viewport:{width:390,height:844},deviceScaleFactor:2,hasTouch:true,ignoreHTTPSErrors:true,colorScheme:'dark'});
 const page=await context.newPage(),checks=[],requests=[],manifest=[];
 const save=()=>fs.writeFileSync(path.join(out,'checks.json'),JSON.stringify({browser:browser.version(),checks,requests},null,2));
 const log=(name,details={})=>{checks.push({name,details});console.log('PASS',name);save();};
 page.on('request',r=>{if(r.url().includes('/api/v1/'))requests.push({method:r.method(),url:r.url()});});
 const writes=()=>requests.filter(r=>r.method==='PUT'&&r.url.includes('/playback/progress')).length;
 const height=width=>width===768?1024:width===390?844:width===320?568:900;
 const media=()=>page.locator('audio:not([data-preview-audio])');
 const status=()=>page.getByText(/跟读位置停在高亮处|暂按段落块定位/);
 const ready=async()=>{await page.locator('.p0-capsule').waitFor();await status().waitFor();assert.equal(await media().evaluate(a=>a.paused),true);};
 try{
  await login(page);await page.locator('.library-toolbar').waitFor();
  await mock(page,'minimax',{seconds_per_char:0.025});
  const provider=await api(page,'POST','/admin/tts/providers',{kind:'minimax',label:'合成来源',base_url:'http://mock-tts:8101',secret:'mock-key'});
  const models=await api(page,'GET',`/admin/tts/providers/${provider.id}/models`);
  const model=await configurePreset(page,models.items.find(m=>m.model_key==='speech-2.8-hd'),{voice_key:'旁白_温柔'});
  async function makeBook(title){
   const book=await api(page,'POST','/books',{title,author:'示例作者'});
   const directory=await api(page,'POST',`/books/${book.id}/chapters`,{title:'第一章　海上的灯'},{'If-Match':'"1"'});
   const chapter=directory.chapters[0];
   const text=Array.from({length:145},(_,i)=>`${i+1}、窗外的风比傍晚更紧了，码头那边传来铁链碰撞的声音。她把信收进口袋，向灯塔走去。中😀Á。`).join('\n');
   const section=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'二、没有邮票的信',text},{'If-Match':`"${chapter.version}"`});
   const next=(await api(page,'GET',`/books/${book.id}`)).chapters[0];
   const missing=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'没有音频的节',text:'合成正文。'},{'If-Match':`"${next.version}"`});
   const job=await generate(page,section,model);await done(page,job.id);
   const view=await api(page,'GET',`/sections/${section.id}/audio`);
   return {book,chapter,section,missing,rid:view.effective_rendition_id,url:s=>`${origin}/books/${book.id}/chapters/${chapter.id}/sections/${s.id}`};
  }
  const a=await makeBook('月下来信'),b=await makeBook('另一部合成书');
  const timings=await api(page,'GET',`/audio/${a.rid}/timings?format=stored-chunks-v1`);assert.ok(timings.chunks.length>1);
  await api(page,'PUT','/playback/progress',{rendition_id:a.rid,position_ms:23000,duration_ms:timings.duration_ms,completed:false,client_ts_ms:Date.now()});
  await page.addInitScript(()=>localStorage.setItem('taleshelf:read-along','on'));
  // Enable follow through the actual user control, independent of preference defaults.
  await page.goto(a.url(a.section));await page.getByRole('button',{name:'跟读',exact:true}).waitFor();
  if(await page.getByRole('button',{name:'跟读',exact:true}).getAttribute('aria-pressed')!=='true')await page.getByRole('button',{name:'跟读',exact:true}).click();
  await ready();
  // Desktop reader keys keep their native scrolling until real playback starts.
  await page.setViewportSize({width:1440,height:900});
  const keyboardBook=await makeBook('键盘合成验证');
  await page.goto(keyboardBook.url(keyboardBook.section));await ready();
  const focusReader=()=>page.locator('.section-main').evaluate(n=>{n.tabIndex=-1;n.focus();n.scrollTop=0;});
  await focusReader();
  await page.evaluate(()=>{window.fe16Keys=[];window.addEventListener('keydown',e=>{if([' ','ArrowLeft','ArrowRight'].includes(e.key))window.fe16Keys.push({key:e.key,canceled:e.defaultPrevented,trusted:e.isTrusted});});});
  const scroll=()=>page.locator('.section-main').evaluate(n=>({reader:n.scrollTop,page:window.scrollY}));
  const keyPosition=await media().evaluate(a=>a.currentTime),keyWrites=writes(),scrollBefore=await scroll();
  for(const key of ['ArrowLeft','ArrowRight','Space'])await page.keyboard.press(key);
  await page.waitForTimeout(600);const scrollAfter=await scroll();
  assert.ok(scrollAfter.reader>scrollBefore.reader||scrollAfter.page>scrollBefore.page,JSON.stringify({scrollBefore,scrollAfter}));
  assert.deepEqual(await page.evaluate(()=>window.fe16Keys.map(e=>[e.canceled,e.trusted])),[[false,true],[false,true],[false,true]]);
  assert.equal(await media().evaluate(a=>a.paused),true);assert.equal(await media().evaluate(a=>a.currentTime),keyPosition);assert.equal(writes(),keyWrites);
  log('desktop-ready-reader-keys-scroll-without-play-seek-or-progress',{scrollBefore,scrollAfter});
  await page.locator('.p0-capsule button[aria-label="播放"]').focus();await page.keyboard.press('Space');await playing(page);
  await page.locator('.p0-capsule button[aria-label="暂停"]').waitFor();
  await focusReader();await page.keyboard.press('Space');
  assert.equal(await media().evaluate(a=>a.paused),true);
  const pausedPosition=await media().evaluate(a=>a.currentTime);await page.keyboard.press('ArrowRight');
  assert.ok(Math.abs(await media().evaluate(a=>a.currentTime)-pausedPosition-15)<0.5);
  assert.deepEqual(await page.evaluate(()=>window.fe16Keys.slice(-2).map(e=>[e.canceled,e.trusted])),[[true,true],[true,true]]);
  log('desktop-focused-dock-play-enables-global-playback-shortcuts');
  await page.goto(a.url(a.section));await ready();
  for(const width of [390,768,1440,320]){
   await page.setViewportSize({width,height:height(width)});
   for(const theme of ['dark','light']){
    await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);
    const before=writes();await page.reload();await ready();await page.waitForTimeout(3300);
    assert.ok(Math.abs(await media().evaluate(a=>a.currentTime)-20)<0.5);
    assert.equal(writes(),before,'opening and audio polling must not write playback progress');
    const layout=await page.evaluate(()=>({doc:document.documentElement.scrollWidth,body:document.body.scrollWidth,width:innerWidth,height:innerHeight,controls:[...document.querySelectorAll('.p0-capsule button')].filter(b=>b.getClientRects().length).map(b=>({label:b.getAttribute('aria-label'),width:b.getBoundingClientRect().width,height:b.getBoundingClientRect().height}))}));
    assert.ok(layout.doc<=width&&layout.body<=width,JSON.stringify(layout));
    assert.ok(layout.controls.find(c=>c.label==='播放').width>=44);
    assert.equal(layout.height,height(width));
    if(width===768){
     for(const label of ['后退 15 秒','前进 15 秒'])assert.equal(await page.locator('.p0-capsule').getByRole('button',{name:label,exact:true}).isVisible(),true);
     for(const label of ['播放进度','播放速度','睡眠定时'])assert.equal(await page.locator('.p0-capsule').getByLabel(label,{exact:true}).isVisible(),true);
    }
    if([390,768,1440].includes(width)){
     for(const bottom of [false,true]){
      await page.locator('.section-main').evaluate((n,end)=>{const t=getComputedStyle(n).overflowY;if(t==='auto'||t==='scroll')n.scrollTop=end?n.scrollHeight:0;else window.scrollTo(0,end?document.body.scrollHeight:0);},bottom);
      await page.evaluate(()=>document.fonts.ready);
      const name=`ready-fe16${bottom?'-bottom':''}-${width}-${theme}`;
      const actual=path.join(out,name+'-actual.png');await page.screenshot({path:actual});
      manifest.push({name,actual,design:`/design/p0-rebuild/design09/png/${name}.png`,viewport:{width,height:height(width)},theme,caption:'Approved FE-16 reference / isolated synthetic real section. Text, cover and saved time differ.'});
     }
    }
    log(`ready-no-play-no-progress-${width}-${theme}`,layout);
   }
  }
  await page.setViewportSize({width:390,height:844});await page.emulateMedia({colorScheme:'dark'});await page.reload();await ready();
  await page.locator('.section-main').evaluate(n=>{n.scrollTop=n.scrollHeight;window.scrollTo(0,document.body.scrollHeight);});
  const play=page.locator('.p0-capsule button[aria-label="播放"]');await play.focus();
  const focus=await play.evaluate(n=>({active:document.activeElement===n,outline:getComputedStyle(n).outlineStyle,boxShadow:getComputedStyle(n).boxShadow}));
  assert.equal(focus.active,true);await page.screenshot({path:path.join(out,'focus-bottom-390.png')});log('keyboard-focus-at-section-bottom',focus);
  await play.tap();await playing(page);
  assert.ok(await media().evaluate(a=>a.currentTime>=19.5&&a.currentTime<25));log('touch-dock-starts-resume-at-bottom');
  for(const width of [768,1440]){
   await page.setViewportSize({width,height:height(width)});await page.reload();await ready();
   const expected=await media().evaluate(a=>a.currentTime),before=writes();
   await page.locator('.section-main').evaluate(n=>{n.scrollTop=n.scrollHeight;window.scrollTo(0,document.body.scrollHeight);});
   await page.locator('.p0-capsule button[aria-label="播放"]').tap();await playing(page);
   const actual=await media().evaluate(a=>a.currentTime);assert.ok(actual>=expected-0.5&&actual<expected+3);
   log(`touch-resume-at-bottom-${width}`,{expected,actual,writesBefore:before,writesAfter:writes()});
  }
  // SPA navigation must retain A while opening a section in B.
  await page.evaluate(url=>{const link=document.createElement('a');link.href=url;document.body.append(link);link.click();link.remove();},b.url(b.section));
  await page.waitForURL(b.url(b.section));await page.locator('.section-main').waitFor();await page.waitForTimeout(3500);
  assert.equal(await media().getAttribute('data-rendition'),a.rid);assert.equal(await media().evaluate(a=>a.paused),false);log('playing-A-survives-opening-B');
  // A full reload creates a fresh idle provider, then prepares B.
  await page.reload();await ready();const prior=writes();
  await page.evaluate(()=>{const a=document.createElement('a');a.href='/library';document.body.append(a);a.click();a.remove();});
  await page.locator('.library-toolbar').waitFor();assert.equal(await page.locator('.p0-player').count(),0);assert.equal(await media().getAttribute('src'),null);assert.equal(writes(),prior);log('leaving-unplayed-ready-clears-source-without-progress');
  await page.goto(a.url(a.missing));await page.locator('.section-main').waitFor();await page.waitForTimeout(3500);assert.equal(await page.locator('.p0-player').count(),0);log('missing-audio-retains-generation-entry-without-dock');
  await page.goto(a.url(a.section));await ready();
  const cue=timings.chunks[1];
  const paragraph=page.locator('.rl-body p[data-start]').filter({hasText:'窗外'});const offsets=await paragraph.evaluateAll(nodes=>nodes.map(n=>Number(n.dataset.start)));
  const offset=offsets.find(n=>n>=cue.start_char&&n<cue.end_char);assert.ok(offset!==undefined);
  const p=page.locator(`.rl-body p[data-start="${offset}"]`);await p.scrollIntoViewIfNeeded();await p.tap();
  const action=page.getByRole('button',{name:'从所在块开头播放',exact:true});await action.waitFor();const before=writes();await action.tap();await playing(page);
  const position=await media().evaluate(a=>a.currentTime);assert.ok(position>=cue.start_ms/1000-0.5&&position<cue.start_ms/1000+3);log('ready-paragraph-touch-starts-at-stored-block-boundary',{position,target:cue.start_ms/1000,writesBefore:before,writesAfter:writes()});
  // Check both the reference short screen and the taller earlier acceptance
  // size. Identity alone misses a paragraph whose first line is behind header.
  const focusGeometry=()=>page.evaluate(()=>{
   const n=document.activeElement,r=n.getBoundingClientRect(),main=document.querySelector('.section-main'),m=main.getBoundingClientRect(),header=document.querySelector('.p0-header')?.getBoundingClientRect(),dock=document.querySelector('.p0-player').getBoundingClientRect();
   const elementScroll=['auto','scroll'].includes(getComputedStyle(main).overflowY);
   let firstChar=null;
   if(n.matches('p[data-start]')){
    const text=n.querySelector('.reading-paragraph-text'),walker=document.createTreeWalker(text,NodeFilter.SHOW_TEXT);let node;
    while((node=walker.nextNode())&&!node.textContent.trim()){}
    if(node){const range=document.createRange();range.setStart(node,0);range.setEnd(node,1);const c=range.getBoundingClientRect(),hit=document.elementFromPoint(c.x+c.width/2,c.y+c.height/2);firstChar={top:c.top,bottom:c.bottom,hit:!!hit&&n.contains(hit)};}
   }
   return {tag:n.tagName,start:n.dataset.start,className:n.className,rect:{top:r.top,bottom:r.bottom,left:r.left,right:r.right},firstChar,readable:{top:Math.max(0,header?.bottom??0,elementScroll?m.top:0),bottom:Math.min(innerHeight,dock.top,elementScroll?m.bottom:innerHeight)}};
  });
  const assertReadable=g=>{assert.ok(g.rect.top>=g.readable.top-1&&g.rect.bottom<=g.readable.bottom+1&&g.rect.left>=0&&g.rect.right<=320,JSON.stringify(g));if(g.tag==='P')assert.equal(g.firstChar?.hit,true,JSON.stringify(g));};
  for(const shortHeight of [568,844])for(const theme of ['dark','light']){
   await page.setViewportSize({width:320,height:shortHeight});await page.emulateMedia({colorScheme:theme});
   for(const mode of ['touch','keyboard']){
    await page.goto(a.url(a.section));await ready();
    await page.locator('.section-main').evaluate(n=>{n.scrollTop=n.scrollHeight;window.scrollTo(0,document.body.scrollHeight);});
    const last=page.locator('.rl-body p[data-start]').last();
    if(mode==='touch'){await last.tap();await page.getByRole('button',{name:'从所在块开头播放',exact:true}).tap();}
    else{await last.focus();await page.keyboard.press('Enter');}
    await playing(page);await page.waitForTimeout(1200);
    const geometry=await focusGeometry();assert.equal(geometry.tag,'P');assertReadable(geometry);
    await page.screenshot({path:path.join(out,`focus-block-start-320-${shortHeight}-${theme}-${mode}.png`)});
    log(`block-start-focus-readable-320-${shortHeight}-${theme}-${mode}`,geometry);
   }
   await page.goto(a.url(a.section));await ready();
   await page.locator('.section-main').evaluate(n=>{n.scrollTop=n.scrollHeight;window.scrollTo(0,document.body.scrollHeight);});
   const last=page.locator('.rl-body p[data-start]').last(),lastStart=await last.getAttribute('data-start'),before=writes();
   await last.tap();await page.locator('.rl-actrow .rl-pill').focus();const actionGeometry=await focusGeometry();assertReadable(actionGeometry);
   await page.keyboard.press('Escape');await page.locator('.rl-actrow').waitFor({state:'detached'});await page.waitForTimeout(500);
   const restoredGeometry=await focusGeometry();assert.equal(restoredGeometry.start,lastStart);assertReadable(restoredGeometry);assert.equal(writes(),before);
   await page.screenshot({path:path.join(out,`focus-escape-restored-320-${shortHeight}-${theme}.png`)});
   log(`action-child-Escape-restores-readable-paragraph-320-${shortHeight}-${theme}`,{actionGeometry,restoredGeometry});
  }
  await require('./fe-16-regressions.cjs')({page,a,b,model,models,makeBook,media,ready,writes,log});
  await require('./fe-16-transport.cjs')({page,makeBook,model,media,ready,log});
  // Final comparisons use the external approved assets; no references enter Git.
  fs.writeFileSync(path.join(out,'design-reference-hashes.json'),JSON.stringify(manifest.map(m=>({name:m.name,sha256:require('node:crypto').createHash('sha256').update(fs.readFileSync(m.design)).digest('hex')})),null,2));
  await compare(browser,manifest);log('design-comparisons-created',{count:manifest.length});
  fs.writeFileSync(path.join(out,'report.md'),`FE-16 隔离环境下的播放器就绪检查通过。详见 checks.json、对照图、focus-bottom-390.png 和 commands.txt。iPhone Safari、真机出声和锁屏播放需单独验证。\n`);
 }catch(error){save();await page.screenshot({path:path.join(out,'failure.png')}).catch(()=>{});fs.writeFileSync(path.join(out,'failure.txt'),error.stack);throw error;}
 finally{await context.close();await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
