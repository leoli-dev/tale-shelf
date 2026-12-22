const turboModel = 'speech-2.8-turbo';
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const {createHash,randomUUID}=require('node:crypto');
const {chromium}=require('playwright-core');
const {executablePath,compare}=require('./design-compare.cjs');
const {Evidence}=require('./core-01-evidence.cjs');
const {configurePreset,api,login,until,mock,done,generate,playing,origin,out}=require('./tts-09-support.cjs');
const phase=process.env.PHASE;
const statePath=path.join(out,'fixture.json');
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage','--autoplay-policy=no-user-gesture-required']});
 const context=await browser.newContext({viewport:{width:1440,height:900},deviceScaleFactor:2,ignoreHTTPSErrors:true,colorScheme:'dark',...(phase==='restored'?{storageState:path.join(out,'before-restore-session.json')}:{})});
 const page=await context.newPage();const evidence=new Evidence(browser);evidence.observe(page);const pairs=[],playback=[],geometry=[];
 async function measureComponents(){
  const reference=await context.newPage();
  for(const width of [320,390,768,1440]){
   await page.setViewportSize({width,height:900});await reference.setViewportSize({width,height:900});
   await reference.goto('http://references:8000/p0-rebuild/provider.html');await reference.evaluate(()=>document.fonts.ready);
   const measure=()=>{const card=document.querySelector('.p0-card'),cell=document.querySelector('.p0-table td'),table=document.querySelector('.p0-table');const box=n=>{const s=getComputedStyle(n),r=n.getBoundingClientRect();return{width:r.width,x:r.x,paddingTop:parseFloat(s.paddingTop),paddingRight:parseFloat(s.paddingRight),paddingBottom:parseFloat(s.paddingBottom),paddingLeft:parseFloat(s.paddingLeft),fontSize:parseFloat(s.fontSize),radius:s.borderRadius};};return{card:box(card),cell:box(cell),table:box(table)};};
   const actual=await page.evaluate(measure),design=await reference.evaluate(measure);
   for(const key of ['paddingTop','paddingRight','paddingBottom','paddingLeft','radius'])assert.equal(actual.card[key],design.card[key],`card ${key} at ${width}`);
   for(const key of ['paddingTop','paddingRight','paddingBottom','paddingLeft','fontSize'])assert.equal(actual.cell[key],design.cell[key],`cell ${key} at ${width}`);
   assert.ok(Math.abs(actual.card.width-design.card.width)<=2,`card width at ${width}: ${actual.card.width} vs ${design.card.width}`);
   const scroll=page.getByRole('region',{name:'备份记录表格'});
   const usability=await scroll.evaluate(n=>{n.scrollLeft=n.scrollWidth;const links=[...n.querySelectorAll('a,button')].filter(x=>x.getClientRects().length).map(x=>{const r=x.getBoundingClientRect();return{text:x.textContent,width:r.width,height:r.height};});return{clientWidth:n.clientWidth,scrollWidth:n.scrollWidth,end:n.scrollLeft,links,columns:[...n.querySelectorAll('th')].map(x=>x.getBoundingClientRect().width)};});
   assert.ok(usability.columns.every(w=>w>=80));assert.ok(usability.links.every(x=>x.width>=44&&x.height>=40));
   const reachable=await scroll.evaluate(n=>{const last=n.querySelector('button'),r=last.getBoundingClientRect(),box=n.getBoundingClientRect();return r.left>=box.left&&r.right<=box.right;});assert.ok(reachable,'Rightmost action is reachable at scroll end');
   if(width<768)await page.screenshot({path:path.join(out,`backups-actions-scrolled-${width}.png`),fullPage:true});
   await scroll.focus();await page.keyboard.press('Home');await scroll.evaluate(n=>{n.scrollLeft=0;n.blur();});
   geometry.push({width,actual,design,usability,reachable,context:'Four backup columns retain a 620px minimum inside a keyboard-focusable horizontal scroll region; provider reference has different columns/content.'});
  }
  await reference.close();await page.setViewportSize({width:1440,height:900});
 }
 async function measureConfirmation(){
  const reference=await context.newPage();
  for(const width of [390,1440]){
   await page.setViewportSize({width,height:900});await reference.setViewportSize({width,height:900});await reference.goto('http://references:8000/p0-rebuild/states.html');
   // The locked reference explicitly documents its gallery-only placement
   // overrides. Measure the governing dialog in the standalone runtime context.
   const gallery=await reference.locator('.p0-dialog').first().boundingBox();
   await reference.evaluate(()=>{const dialog=document.querySelector('.p0-dialog');document.body.append(dialog);document.querySelector('.gallery').remove();});
   const measure=n=>{const s=getComputedStyle(n),r=n.getBoundingClientRect();const actions=n.querySelector('.confirm-dialog-actions,.row-end');return{width:r.width,paddingLeft:parseFloat(s.paddingLeft),paddingTop:parseFloat(s.paddingTop),paddingBottom:parseFloat(s.paddingBottom),radius:s.borderRadius,gap:parseFloat(getComputedStyle(actions).gap),contentMargin:parseFloat(getComputedStyle(actions).marginTop)};};
   const actual=await page.getByRole('dialog').evaluate(measure),design=await reference.locator('.p0-dialog').evaluate(measure);
   for(const key of Object.keys(actual))assert.equal(actual[key],design[key],`confirmation ${key} at ${width}`);
   geometry.push({confirmation:true,width,actual,design,gallery,context:'states.html gallery is static and hides its mobile handle; the documented standalone dialog is centered on desktop and full-width at the mobile bottom.'});
  }
  await reference.close();await page.setViewportSize({width:1440,height:900});
 }
 async function capture(name,reference){await evidence.matrix(page,name);for(const width of [390,1440]){await page.setViewportSize({width,height:width===390?844:900});await page.evaluate(()=>document.fonts.ready);const actual=path.join(out,`${name}-${width}.png`);await page.screenshot({path:actual,fullPage:true});pairs.push({name:`${name}-${width}`,actual,design:`/design/p0-rebuild/png/${reference}-${width}.png`,viewport:page.viewportSize(),caption:`CORE-06 synthetic ${name} | locked ${reference} component reference; backup content follows CORE-06 mapping.`});}await page.setViewportSize({width:1440,height:900});}
 try{
  if(phase==='seed'||phase==='backup'){
   let state;
   if(phase==='seed'){
   await login(page);await page.getByRole('heading',{name:'书库',exact:true}).waitFor();
   await page.goto(origin+'/admin/backups');await page.getByText('还没有备份。点击「立即备份」创建第一份。',{exact:true}).waitFor();await capture('backups-empty','provider');
   let release;let arrived;const seen=new Promise(resolve=>{arrived=resolve;});const hold=new Promise(resolve=>{release=resolve;});
   await page.route('**/api/v1/admin/backups',async route=>{arrived();await hold;await route.continue().catch(()=>{});});await page.reload();await seen;await page.getByText('正在读取备份…',{exact:true}).waitFor();await capture('backups-loading','provider');release();await page.unroute('**/api/v1/admin/backups');await page.getByText('还没有备份。点击「立即备份」创建第一份。',{exact:true}).waitFor();
   await page.route('**/api/v1/admin/backups',route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'synthetic failure'}})}).catch(()=>{}));await page.reload();await page.getByText(/备份列表没有(?:加载出来|更新)，请重试。/).waitFor();await capture('backups-error','provider');await page.unroute('**/api/v1/admin/backups');await page.getByRole('button',{name:'重试',exact:true}).click();await page.getByText('还没有备份。点击「立即备份」创建第一份。',{exact:true}).waitFor();
   await mock(page,'minimax');
   const provider=await api(page,'POST','/admin/tts/providers',{kind:'minimax',label:'备份演练模拟来源',base_url:'http://mock-tts:8101',secret:'mock-key'});
   await api(page,'POST',`/admin/tts/providers/${provider.id}/refresh`);
   let model=(await api(page,'GET',`/admin/tts/providers/${provider.id}/models`)).items.find(m=>m.model_key===turboModel);assert.ok(model);
   model=await configurePreset(page,model);
   const texts=[1,2].map(i=>Buffer.from(`第${i}节，合成内容只用于备份演练。`.repeat(25)));
   const draft=await api(page,'POST','/imports',{book_title:'备份演练合成书',chapters:[{title:'第一章',files:texts.map((text,i)=>({rel_path:`第一章/${i+1}.txt`,title:`合成节${i+1}`,byte_size:text.length,sha256:hash(text)}))}]},{'Idempotency-Key':randomUUID()});
   for(const [idx,text]of texts.entries()){const session=await(await page.request.get(origin+'/api/v1/auth/session')).json();const uploaded=await page.request.put(origin+`/api/v1/imports/${draft.id}/files/${idx}`,{headers:{Origin:origin,'X-CSRF-Token':session.csrf_token,'Content-Type':'application/octet-stream','X-Content-SHA256':hash(text)},data:text});assert.equal(uploaded.status(),200,await uploaded.text());}
   const book=await api(page,'POST',`/imports/${draft.id}/commit`,{skip_failed:false}, {'Idempotency-Key':randomUUID()});const chapter=book.chapters[0];assert.equal(chapter.sections.length,2);
   state={book:book.id,chapter:chapter.id,model,sections:[]};
   for(const summary of chapter.sections){const section=await api(page,'GET',`/sections/${summary.id}`);await done(page,(await generate(page,section,model)).id);const audio=await api(page,'GET',`/sections/${summary.id}/audio`);const rendition=audio.items[0];const r=await page.request.get(origin+`/api/v1/audio/${rendition.id}/file`);assert.equal(r.status(),200);state.sections.push({id:section.id,revision:section.current_revision.id,rendition:rendition.id,sha256:hash(await r.body())});}
   fs.writeFileSync(statePath,JSON.stringify(state,null,2));
   return;
   }
   state=JSON.parse(fs.readFileSync(statePath));await login(page);await page.locator('.library-toolbar').waitFor();
   const defaults=await api(page,'GET',`/books/${state.book}/tts-defaults`);assert.equal(defaults.preset_id,'core06-private');assert.equal(defaults.is_explicit,true);assert.equal(defaults.options.speed,.75);assert.equal((await api(page,'GET','/tts/presets')).items.some(p=>p.id==='core06-private'),false);state.defaults=defaults;
   await page.goto(origin+'/admin/backups');await page.getByRole('button',{name:'立即备份',exact:true}).waitFor();await page.getByLabel('保留最近',{exact:true}).fill('2');await page.getByRole('button',{name:'保存',exact:true}).click();await page.getByText('已保存保留设置',{exact:true}).waitFor();
   let submit;const pending=new Promise(resolve=>{submit=resolve;});let posts=0;await page.route('**/api/v1/admin/backups',async route=>{if(route.request().method()==='POST'){posts++;await pending;}await route.continue().catch(()=>{});});
   await page.getByRole('button',{name:'立即备份',exact:true}).focus();await page.keyboard.press('Enter');await page.getByRole('button',{name:'正在处理…',exact:true}).waitFor();await capture('backups-pending','provider');assert.equal(posts,1);submit();await page.unroute('**/api/v1/admin/backups');
   const listing=await until(page,()=>api(page,'GET','/admin/backups'),v=>v.items[0]?.status==='ready');const backup=listing.items[0];assert.equal(listing.keep_count,2);state.backup=backup;
   const downloadEvent=page.waitForEvent('download');await page.getByRole('link',{name:'下载',exact:true}).click();const download=await downloadEvent;assert.equal(download.suggestedFilename(),backup.file_name);await download.saveAs(path.join(out,backup.file_name));
   const checkEvent=page.waitForEvent('download');await page.getByRole('link',{name:'校验文件',exact:true}).click();await(await checkEvent).saveAs(path.join(out,backup.file_name+'.sha256'));
   assert.equal(hash(fs.readFileSync(path.join(out,backup.file_name))),backup.sha256);fs.writeFileSync(path.join(out,'archive-name.txt'),backup.file_name);
   const range=await page.request.get(origin+`/api/v1/admin/backups/${backup.id}/download`,{headers:{Range:'bytes=0-99'}});assert.equal(range.status(),206);assert.equal((await range.body()).length,100);assert.equal(range.headers()['content-range'],`bytes 0-99/${backup.byte_size}`);const bad=await page.request.get(origin+`/api/v1/admin/backups/${backup.id}/download`,{headers:{Range:`bytes=${backup.byte_size}-`}});assert.equal(bad.status(),416);
   await until(page,()=>page.getByRole('link',{name:'下载',exact:true}).count(),n=>n===1);await measureComponents();await capture('backups-ready','provider');
   const trigger=page.getByRole('button',{name:'删除',exact:true});await trigger.focus();await page.keyboard.press('Enter');await page.getByRole('dialog',{name:'删除这份备份？'}).waitFor();await measureConfirmation();await capture('backups-delete','states');await page.keyboard.press('Escape');await until(page,()=>trigger.evaluate(n=>n===document.activeElement),Boolean);
   // Delete a second archive through the dangerous confirmation without losing
   // the already downloaded first backup used for restore.
   await page.getByRole('button',{name:'立即备份',exact:true}).click();await until(page,()=>api(page,'GET','/admin/backups'),v=>v.items.filter(b=>b.status==='ready').length===2);await until(page,()=>page.getByRole('button',{name:'删除',exact:true}).count(),n=>n===2);await page.getByRole('button',{name:'删除',exact:true}).first().click();await page.getByRole('dialog').getByRole('button',{name:'删除备份',exact:true}).click();await page.getByText('已删除备份',{exact:true}).waitFor();
   const anon=await browser.newContext({ignoreHTTPSErrors:true});for(const endpoint of ['/admin/backups',`/admin/backups/${backup.id}/download`,`/admin/backups/${backup.id}/checksum`])assert.equal((await anon.request.get(origin+'/api/v1'+endpoint)).status(),401);await anon.close();
   await context.storageState({path:path.join(out,'before-restore-session.json')});fs.writeFileSync(statePath,JSON.stringify(state,null,2));
  }else{
   const state=JSON.parse(fs.readFileSync(statePath));const old=await page.request.get(origin+'/api/v1/me');assert.equal(old.status(),401);
   await login(page);await page.getByRole('heading',{name:'书库',exact:true}).waitFor();const book=await api(page,'GET',`/books/${state.book}`);assert.equal(book.chapters[0].sections.length,2);
   assert.deepEqual(await api(page,'GET',`/books/${state.book}/tts-defaults`),state.defaults);assert.equal((await api(page,'GET','/tts/presets')).items.some(p=>p.id==='core06-private'),false);
   for(const s of state.sections){
    const section=await api(page,'GET',`/sections/${s.id}`);assert.equal(section.current_revision.id,s.revision);
    const audio=await page.request.get(origin+`/api/v1/audio/${s.rendition}/file`);assert.equal(hash(await audio.body()),s.sha256);
    await page.goto(origin+`/books/${state.book}/chapters/${state.chapter}/sections/${s.id}`);await page.getByRole('button',{name:'播放本节',exact:true}).click();await playing(page);
    const before=await page.locator('audio:not([data-preview-audio])').evaluate(a=>a.currentTime);
    await page.waitForFunction(t=>document.querySelector('audio:not([data-preview-audio])')?.currentTime>t+.25,before);
    playback.push({section:s.id,rendition:s.rendition,sha256:s.sha256,before,...await page.locator('audio:not([data-preview-audio])').evaluate(a=>({after:a.currentTime,paused:a.paused,readyState:a.readyState,duration:a.duration}))});
    await page.screenshot({path:path.join(out,`restored-playback-${s.id}.png`)});await page.locator('audio:not([data-preview-audio])').evaluate(a=>a.pause());
   }
   await page.goto(origin+'/admin/backups');await page.getByText('还没有备份。点击「立即备份」创建第一份。',{exact:true}).waitFor();assert.equal((await api(page,'GET','/admin/backups')).keep_count,2);
  }
  await evidence.finish();await compare(browser,pairs);fs.writeFileSync(path.join(out,phase+'-checks.json'),JSON.stringify({source:process.env.SOURCE_SHA,browser:browser.version(),phase,layout:evidence.layout,contrast:evidence.textContrast,comparisons:pairs,geometry,playback,errors:evidence.errors,result:'PASS'},null,2));
 }catch(error){await page.screenshot({path:path.join(out,phase+'-failure.png'),fullPage:true}).catch(()=>{});fs.writeFileSync(path.join(out,phase+'-failure.txt'),String(error.stack)+'\n'+await page.locator('body').innerText().catch(()=>''));throw error;}finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
