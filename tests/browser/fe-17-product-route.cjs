const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core');
const {executablePath,compare}=require('./design-compare.cjs');
const {configurePreset,api,login,mock,generate,done,playing,origin,out}=require('./tts-09-support.cjs');
const workerFixture=require('../fixtures/fe-17-worker.json');
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});
 const context=await browser.newContext({viewport:{width:768,height:900},hasTouch:true,deviceScaleFactor:2,ignoreHTTPSErrors:true});
 const page=await context.newPage();
 try{
  await login(page);await page.locator('.library-toolbar').waitFor();await mock(page,'minimax',{seconds_per_char:.05});
  const provider=await api(page,'POST','/admin/tts/providers',{kind:'minimax',label:'FE17 合成来源',base_url:'http://mock-tts:8101',secret:'mock-key'});
  const models=await api(page,'GET',`/admin/tts/providers/${provider.id}/models`),model=await configurePreset(page,models.items.find(m=>m.model_key==='speech-2.8-hd'),{voice_key:'Calm_Woman',warm:false});
  const book=await api(page,'POST','/books',{title:'逐词示例作者',author:'合成'}),directory=await api(page,'POST',`/books/${book.id}/chapters`,{title:'第一章'},{'If-Match':'"1"'}),chapter=directory.chapters[0];
  const text=workerFixture.text;
  const section=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'逐词定位',text},{'If-Match':`"${chapter.version}"`});
  await done(page,(await generate(page,section,model)).id);
  const audio=await api(page,'GET',`/sections/${section.id}/audio`),id=audio.effective_rendition_id,revision=audio.current_revision_id;
  // Real owner/context/API/media route. Only the STT alignment result is a
  // deterministic synthetic response, never a provider listening claim.
  const words=workerFixture.timings.words;
  let granularity='word',attempt='done',shift=0,forceCalls=0,timingReads=0;
  const forceReplies=[],manifest=[];
  await page.route(`**/api/v1/audio/${id}/timings`,route=>{timingReads++;return route.fulfill({contentType:'application/json',headers:{'x-rendition-id':id,'x-section-id':section.id,'x-revision-id':revision,'x-current-revision-id':revision,'x-alignment-status':attempt},body:JSON.stringify({version:1,granularity,chunks:workerFixture.timings.chunks,...(granularity==='word'?{words:words.map(w=>({...w,start:w.start+shift,end:w.end+shift}))}:{})})});});
  await page.route(`**/api/v1/audio/${id}/alignment`,async route=>{
   if(route.request().method()==='POST'){
    forceCalls++;const response=await route.fetch(),reply=await response.json();forceReplies.push({status:response.status(),body:reply});assert.equal(response.status(),202);assert.ok(['queued','running'].includes(reply.status));attempt=reply.status;await route.fulfill({response});
   }else await route.fulfill({contentType:'application/json',body:JSON.stringify({status:attempt,granularity})});
  });
  await page.goto(`${origin}/books/${book.id}/chapters/${chapter.id}/sections/${section.id}`);
  await page.locator('.p0-capsule button[aria-label="播放"]').waitFor();const toggle=page.getByRole('button',{name:'跟读',exact:true});if(await toggle.getAttribute('aria-pressed')!=='true')await toggle.click();await page.getByText(/按字定位/).waitFor();
  await page.evaluate(async()=>{await document.fonts.load('18px "Noto Serif SC"');await document.fonts.ready;});
  await page.locator('.p0-capsule button[aria-label="播放"]').click();await playing(page);
  await page.locator('audio:not([data-preview-audio])').evaluate(a=>a.currentTime=40);await page.waitForTimeout(1200);
  const box=await page.locator('.section-main').boundingBox();await page.mouse.move(box.x+box.width/2,350);await page.mouse.wheel(0,500);await page.getByRole('button',{name:'回到朗读位置',exact:true}).click();await page.waitForTimeout(1000);
  const result=await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>{const range=[...CSS.highlights.get('taleshelf-current')][0],r=range.getBoundingClientRect(),main=document.querySelector('.section-main'),m=main.getBoundingClientRect(),dock=document.querySelector('.p0-player').getBoundingClientRect();resolve({text:range.toString(),time:document.querySelector('audio:not([data-preview-audio])').currentTime,range:{top:r.top,bottom:r.bottom,center:r.top+r.height/2},main:{top:m.top,bottom:m.bottom,overflow:getComputedStyle(main).overflowY},dockTop:dock.top,focus:document.activeElement.matches('.reading-paragraph')});})));
  const expected=words.findLast(w=>w.start<=result.time),newline=text.indexOf('\n',expected.range[0]);assert.equal(result.text,text.slice(expected.range[0],Math.min(expected.range[1],newline<0?text.length:newline)));assert.ok(['auto','scroll'].includes(result.main.overflow));assert.ok(result.main.top>=0);assert.ok(result.range.top>=result.main.top&&result.range.bottom<result.dockTop-12);assert.ok(Math.abs(result.range.center-(result.main.top+Math.min(result.main.bottom,result.dockTop-12))/2)<100);assert.equal(result.focus,true);
  await page.screenshot({path:path.join(out,'product-route-768-word-visible.png')});fs.writeFileSync(path.join(out,'product-route-768.json'),JSON.stringify(result,null,2));console.log('PASS normal-product-route-768-native-clock-and-range');
  const seek=async()=>{await page.locator('audio:not([data-preview-audio])').evaluate(a=>a.currentTime=40);await page.waitForTimeout(1000);};
  const rejoin=async()=>{const button=page.getByRole('button',{name:'回到朗读位置',exact:true});if(await button.count())await button.click();await page.waitForTimeout(1000);};
  const nextRead=async()=>{const before=timingReads;await page.evaluate(id=>window.dispatchEvent(new CustomEvent('taleshelf:alignment-changed',{detail:id})),id);for(let n=0;n<100&&timingReads===before;n++)await page.waitForTimeout(100);assert.ok(timingReads>before,'timings refresh must complete within 10 seconds');};
  const hold=async()=>{const box=await page.locator('.section-main').boundingBox();await page.mouse.move(box.x+box.width/2,350);await page.mouse.wheel(0,40);await page.getByRole('button',{name:'回到朗读位置',exact:true}).waitFor();};
  for(const width of [390,1440])for(const theme of ['dark','light']){
   await page.setViewportSize({width,height:width===390?844:900});await page.reload();await page.locator('.p0-capsule button[aria-label="播放"]').waitFor();await page.locator('.p0-capsule button[aria-label="播放"]').click();await playing(page);
   await page.evaluate(theme=>{document.documentElement.dataset.preferenceTheme=theme;window.dispatchEvent(new Event('taleshelf:theme'));},theme);assert.equal(await page.evaluate(()=>document.documentElement.dataset.theme),theme);await page.evaluate(()=>document.fonts.ready);await seek();await rejoin();
   async function shot(state){
    await page.evaluate(()=>document.fonts.ready);await page.waitForTimeout(150);
    if(granularity==='word')assert.equal(await page.evaluate(()=>CSS.highlights.get('taleshelf-current')?.size),1);
    const name=`fe17-product-${state}-${width}-${theme}`,actual=path.join(out,name+'-actual.png');await page.screenshot({path:actual});manifest.push({name,actual,design:`/design/p0-rebuild/design09/png/${state}-${width}-${theme}.png`,viewport:page.viewportSize(),theme,caption:'Approved DESIGN-09 complete state and normal product route; native synthetic MP3 with deterministic UTF-16 alignment. Real listening and physical Safe Area remain separate.'});
   }
   await shot('playing');await hold();await shot('hold');await page.getByRole('button',{name:'收起播放条',exact:true}).click();await shot('minimized-hold');await rejoin();await page.getByRole('button',{name:'打开播放条',exact:true}).click();
   await page.locator('.p0-capsule button[aria-label="暂停"]').click();await shot('paused');await page.locator('.p0-capsule button[aria-label="播放"]').click();await playing(page);
   for(const [state,status] of [['aligning','running'],['alignment-failed','failed']]){granularity='chunk';attempt=status;await nextRead();await page.locator('.rl-block').first().waitFor();await rejoin();assert.equal(await page.locator('.rl-status .p0-chip.ok').count(),0,'pending/failed block status keeps the approved neutral dot');await shot(state);}
   granularity='word';attempt='done';await nextRead();await page.waitForFunction(()=>CSS.highlights.has('taleshelf-current'));
  }
  // Genuine UI, actual authorized POST and queued response, synthetic worker
  // completion. Backend generation fencing is covered by the Rust suite.
  const panel=page.getByRole('button',{name:'本节音频面板',exact:true});if(await panel.getAttribute('aria-pressed')!=='true')await panel.click();await page.getByRole('complementary',{name:'本节侧栏',exact:true}).waitFor();
  async function force(expected){await page.getByRole('button',{name:/版本的操作/}).first().click();await page.getByRole('menuitem',{name:'重新生成跟读字幕',exact:true}).click();await page.waitForTimeout(500);assert.equal(forceCalls,expected);assert.equal(forceReplies.at(-1).status,202);}
  await force(1);await page.locator('.rl-status').getByText(/新字幕生成中/).waitFor();assert.equal(await page.locator('.rl-block').count(),0);
  granularity='chunk';attempt='failed';await page.locator('.rl-block').first().waitFor();await page.getByText('跟读字幕生成失败，可以重试',{exact:false}).waitFor();await force(2);
  granularity='word';attempt='done';shift=.25;await nextRead();await page.waitForFunction(()=>CSS.highlights.has('taleshelf-current'));assert.equal(await page.locator('.rl-block').count(),0);
  fs.writeFileSync(path.join(out,'product-force.json'),JSON.stringify({forceCalls,forceReplies,shift,timingReads},null,2));console.log('PASS genuine-menu-force-queued-last-good-and-retry-generation-replacement');
  fs.writeFileSync(path.join(out,'product-manifest.json'),JSON.stringify(manifest,null,2));await compare(browser,manifest);console.log('PASS normal-product-route-complete-design-pairs',manifest.length);
 }finally{await context.close();await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
