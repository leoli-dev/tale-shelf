const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {randomUUID}=require('node:crypto');
const {chromium}=require('playwright-core'),{executablePath,compare}=require('./design-compare.cjs');
const {Evidence}=require('./core-01-evidence.cjs');
const {api,login,until,mock,done,origin}=require('./tts-09-support.cjs');
const out=process.env.EVIDENCE_DIR,checks=[],receipts=[],pairs=[],geometry=[],pageErrors=[];
const file=name=>path.join(out,name);
const readUrl=b=>`${origin}/books/${b.id}/chapters/${b.chapter}/sections/${b.section}`;
function save(){fs.writeFileSync(file('checks.json'),JSON.stringify({source:process.env.SOURCE_SHA,browser:'138.0.7204.303',checks,receipts,geometry},null,2));}
async function structure(page,title){
 let book=await api(page,'POST','/books',{title,author:'示例作者'});
 book=await api(page,'POST',`/books/${book.id}/chapters`,{title:'第一章　最后一班渡船'},{'If-Match':`"${book.version}"`});
 const chapter=book.chapters[0].id;
 const s=await api(page,'POST',`/chapters/${chapter}/sections`,{title:'四、六点之前',text:'海边的灯塔亮起，邮差走过长街。'.repeat(70).slice(0,980)},{'If-Match':`"${book.chapters[0].version}"`});
 return {id:book.id,chapter,section:s.id};
}
async function preset(page,p,model,voice,name,speed=1,note=''){
 return api(page,'POST','/admin/tts/presets',{provider_id:p.id,model_key:model,voice_key:voice,name,note,options:{speed},enabled:true});
}
async function patch(page,p,changes){
 const groups=await api(page,'GET',`/admin/tts/providers/${p.provider_id}/presets`),current=groups.items.flatMap(g=>g.presets).find(x=>x.id===p.id);
 return api(page,'PATCH',`/admin/tts/presets/${p.id}`,changes,{'If-Match':`"${current.version}"`});
}
async function key(page,node){await node.scrollIntoViewIfNeeded();await node.focus();await page.keyboard.press('Enter');}
const heldRoutes=new Set();
function bounded(promise,label){return new Promise((resolve,reject)=>{const timer=setTimeout(()=>reject(Error(label+" did not settle within 15 seconds")),15000);promise.then(value=>{clearTimeout(timer);resolve(value);},error=>{clearTimeout(timer);reject(error);});});}
async function hold(page,pattern,method='GET'){
 let release,arrive,finish,used=false,error;
 const gate=new Promise(r=>release=r),arrival=new Promise(r=>arrive=r),finished=new Promise(r=>finish=r),records=[];
 const handler=async route=>{
  if(used||route.request().method()!==method)return route.continue();used=true;
  const row={url:route.request().url(),method,body:route.request().postData(),headers:route.request().headers(),state:'fetching'};records.push(row);
  try{const response=await route.fetch({timeout:10000});row.status=response.status();row.state='held';arrive();await gate;await route.fulfill({response});row.state='released';}
  catch(cause){row.state='failed';row.error=String(cause);if(!route.request().failure()?.errorText?.includes('ERR_ABORTED'))error=cause;arrive();}finally{finish();}
 };
 await page.route(pattern,handler);
 const result={get arrival(){return bounded(arrival,'Held route arrival').then(()=>{if(error)throw error;});},records,async release(){
  release();try{if(used)await bounded(finished,'Held route drain');if(error)throw error;}finally{await page.unroute(pattern,handler);heldRoutes.delete(result);receipts.push(...records);save();}
 }};
 heldRoutes.add(result);return result;
}
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});
 assert.equal(browser.version(),'138.0.7204.303');let page;
 try{
  const context=await browser.newContext({viewport:{width:1440,height:900},deviceScaleFactor:2,colorScheme:'dark',ignoreHTTPSErrors:true});page=await context.newPage();page.on('pageerror',error=>pageErrors.push(error.message));const evidence=new Evidence(browser);
  const requests=[];page.on('request',r=>{if(r.url().includes('/api/v1/'))requests.push({url:r.url(),method:r.method(),body:r.postData(),at:Date.now()});});
  await login(page);await page.locator('.library-toolbar').waitFor();
  if(process.env.UX08_PHASE==='setup'){
   await mock(page,'minimax',{seconds_per_char:0.001});await mock(page,'xai',{seconds_per_char:0.001});await mock(page,'voicestudio',{seconds_per_char:0.001});
   const mm=await api(page,'POST','/admin/tts/providers',{kind:'minimax',label:'MiniMax',base_url:'http://voice-fixture:8101',secret:'mock-key'});
   const xai=await api(page,'POST','/admin/tts/providers',{kind:'xai',label:'xAI',base_url:'http://mock-tts:8102',secret:'mock-key'});
   const vs=await api(page,'POST','/admin/tts/providers',{kind:'voicestudio',label:'家里 PC VoiceStudio',base_url:'http://mock-tts:3901',secret:'mock-key'});
   const standard=await preset(page,mm,'speech-2.8-hd','Calm_Woman','温柔女声·标准');
   const slow=await preset(page,mm,'speech-2.8-hd','Calm_Woman','温柔女声·慢读',0.85,'睡前用');
   const turbo=await preset(page,mm,'speech-2.8-turbo','Calm_Woman','快速试读',1.2,'便宜，适合先听一遍');
   const xm=(await api(page,'GET',`/admin/tts/providers/${xai.id}/models`)).items[0];
   const xv=(await api(page,'GET',`/admin/tts/models/${xm.id}/voices`)).items[0];
   const low=await preset(page,xai,xm.model_key,xv.voice_key,'低沉旁白',0.95);
   const vm=(await api(page,'GET',`/admin/tts/providers/${vs.id}/models`)).items;
   const offline=[];for(const [model,name]of [['cosyvoice','儒雅男声'],['indextts2','说书男声']]){const m=vm.find(m=>m.model_key===model);assert.ok(m);const v=(await api(page,'GET',`/admin/tts/models/${m.id}/voices`)).items[0];offline.push(await preset(page,vs,model,v.voice_key,name));}
   await api(page,'PUT',`/admin/tts/presets/${standard.id}/site-default`,undefined,{'If-Match':`"${standard.version}"`});
   const book=await structure(page,'退潮后的邮局'),privateBook=await structure(page,'迁移默认合成书'),disabledBook=await structure(page,'停用默认合成书'),unconfigured=await structure(page,'未配置合成书');
   await api(page,'PUT',`/books/${book.id}/tts-defaults`,{preset_id:standard.id});
   await api(page,'PUT',`/books/${disabledBook.id}/tts-defaults`,{preset_id:slow.id});
   const model=(await api(page,'GET',`/admin/tts/providers/${mm.id}/models`)).items.find(m=>m.model_key==='speech-2.8-hd');
   fs.writeFileSync(file('fixture.json'),JSON.stringify({mm,xai,vs,standard,slow,turbo,low,offline,book,privateBook,disabledBook,unconfigured,model},null,2));
   console.log('UX-08 synthetic setup passed');return;
  }
  const f=JSON.parse(fs.readFileSync(file('fixture.json'))),sheet=()=>page.getByRole('dialog',{name:'生成本节音频',exact:true}),batch=()=>page.getByRole('dialog',{name:'批量生成',exact:true});
  const radio=(p,d=sheet())=>d.locator(`[data-preset="${p.id}"]`);
  async function open(book=f.book){await page.goto(readUrl(book));await page.getByRole('button',{name:/^(生成本节|生成另一版)$/,exact:true}).click();await sheet().getByRole('radiogroup',{name:'选择声音',exact:true}).waitFor();}
  async function close(d=sheet()){await key(page,d.getByRole('button',{name:'关闭',exact:true}).first());await d.waitFor({state:'hidden'});}
  async function assertOnly(d){assert.equal(await d.getByRole('combobox').count(),0);assert.equal(await d.getByRole('searchbox').count(),0);assert.equal(await d.locator('details').count(),0);assert.equal(await d.locator('.preset-picker [role=radio]').count(),6);}
  // Old expanded generation is deliberately rejected for both historical model-switch values.
  for(const enabled of [true,false]){
   await api(page,'PATCH',`/admin/tts/models/${f.model.id}`,{enabled});
   const session=await(await page.request.get(origin+'/api/v1/auth/session')).json();
   for(const [method,endpoint,data]of [
    ['POST',`/sections/${f.unconfigured.section}/generate`,{model_id:f.model.id,voice_key:'Calm_Woman',options:{}}],
    ['PUT',`/books/${f.unconfigured.id}/tts-defaults`,{model_id:f.model.id,voice_key:'Calm_Woman',options:{}}],
    ...['/preview',''].map(suffix=>['POST',`/books/${f.unconfigured.id}/generate-batch${suffix}`,{scope:{kind:'book'},skip_existing:true,model_id:f.model.id,voice_key:'Calm_Woman',options:{}}])]){
     const response=await page.request.fetch(origin+'/api/v1'+endpoint,{method,headers:{Origin:origin,'X-CSRF-Token':session.csrf_token,'Idempotency-Key':randomUUID()},data});assert.equal(response.status(),422);receipts.push({enabled,method,endpoint,status:response.status(),response:await response.json()});
   }
  }
  for(const endpoint of ['/tts/models','/tts/generation-models',`/tts/models/${f.model.id}/voices`])assert.equal((await page.request.get(origin+'/api/v1'+endpoint)).status(),404);
  checks.push('Both expanded admission paths reject single/default/batch preview/batch submit; all three legacy user catalogs are retired.');save();
  // Saved owner-only defaults are readable through the book scope and usable by the reader, never catalog entries.
  assert.ok(!(await api(page,'GET','/tts/presets')).items.some(p=>p.id==='ux08-private'));
  const owned=await api(page,'GET',`/books/${f.privateBook.id}/tts-defaults`);assert.equal(owned.preset_id,'ux08-private');assert.equal(owned.preset.book_only,true);assert.equal(owned.preset.enabled,false);
  await open(f.privateBook);assert.equal(await sheet().getByRole('radio').filter({hasText:'迁移私有慢读'}).count(),0);assert.equal(await radio(f.standard).getAttribute('aria-checked'),'true');await close();
  await page.goto(origin+`/books/${f.privateBook.id}`);await page.getByRole('button',{name:'批量生成',exact:true}).click();await batch().getByRole('radiogroup',{name:'选择声音',exact:true}).waitFor();assert.equal(await batch().getByRole('radio').filter({hasText:'迁移私有慢读'}).count(),0);assert.equal(await radio(f.standard,batch()).getAttribute('aria-checked'),'true');await close(batch());
  await page.goto(readUrl(f.privateBook));const quickResponse=page.waitForResponse(r=>r.request().method()==='POST'&&r.url().endsWith(`/sections/${f.privateBook.section}/generate`));await key(page,page.getByRole('button',{name:'用本书默认声音生成',exact:true}));const privateJob=await(await quickResponse).json();assert.equal(privateJob.preset_id,'ux08-private');assert.equal(privateJob.options.speed,0.75);await done(page,privateJob.id);
  checks.push('Migrated disabled private default is absent from both sheets, which select the visible site fallback; the scoped reader quick path preserves its private speed 0.75.');save();
  // A disabled explicit preset stays explicit and unavailable; deletion releases it to a site fallback without authorizing quick generation.
  await patch(page,f.slow,{enabled:false});const unavailable=await api(page,'GET',`/books/${f.disabledBook.id}/tts-defaults`);assert.equal(unavailable.preset_id,f.slow.id);assert.equal(unavailable.effective_preset_id,null);
  await page.goto(readUrl(f.disabledBook));const count=requests.filter(r=>r.method==='POST'&&r.url.endsWith('/generate')).length;await key(page,page.getByRole('button',{name:'生成本节音频',exact:true}));await sheet().getByRole('radiogroup',{name:'选择声音',exact:true}).waitFor();assert.equal(requests.filter(r=>r.method==='POST'&&r.url.endsWith('/generate')).length,count);await close();await patch(page,f.slow,{enabled:true});
  checks.push('Disabled explicit public default remains unavailable and cannot enqueue automatically.');
  // Fixture health is real mock HTTP health, not a browser interception.
  await mock(page,'voicestudio',{offline:true});await api(page,'POST',`/admin/tts/providers/${f.vs.id}/test`);
  await open();await assertOnly(sheet());assert.equal(await radio(f.standard).getAttribute('aria-checked'),'true');assert.equal(await radio(f.offline[0]).getAttribute('aria-disabled'),'true');
  assert.equal(await sheet().getByRole('link',{name:'管理预设 ›'}).count(),1);
  // Four raw locked reference comparisons plus measured component departures.
  const measure=(reference)=>{const dialog=document.querySelector(reference?'.p0-dialog[aria-labelledby="gen-h"]':'dialog[open].generate-sheet');if(!dialog)throw Error('Expected generation dialog is absent');const box=n=>{if(!n)return null;const r=n.getBoundingClientRect(),s=getComputedStyle(n);if(!r.width||!r.height)throw Error('Measured generation element has a zero rectangle');return{x:r.x,y:r.y,width:r.width,height:r.height,font:s.fontSize,padding:s.padding,gap:s.gap};};const row=dialog.querySelector('[role=radio]');return{dialog:box(dialog),row:box(row?.closest('li')),title:box(row?.querySelector('b')),radio:box(row?.querySelector('.p0-radio')),body:box(dialog.querySelector('.body')),footer:box(dialog.querySelector('.foot')),empty:box(dialog.querySelector('.preset-empty,.ux-empty-pick'))};};
  for(const [width,theme,reference]of [[1440,'dark','generate-1440.png'],[1440,'light','generate-1440-light.png'],[390,'dark','generate-390.png']]){
   await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);await page.evaluate(()=>document.fonts.ready);await page.evaluate(()=>document.querySelector('dialog[open] .body').scrollTo(0,0));
   const actual=file(`generate-${width}-${theme}.png`);await page.screenshot({path:actual});pairs.push({name:`generate-${width}-${theme}`,actual,design:`/design/ui-reference/png/${reference}`,viewport:{width,height:width===390?844:900},theme,caption:'Locked raw UX-08 reference / implementation. Synthetic catalog and reader background; controls and measured departures are recorded in checks.json.'});
   const referencePage=await context.newPage();await referencePage.setViewportSize({width,height:width===390?844:900});await referencePage.emulateMedia({colorScheme:theme});await referencePage.goto('http://references:8000/ui-reference/generate.html');
   await referencePage.evaluate(t=>document.documentElement.dataset.theme=t,theme);
   geometry.push({width,theme,reference:await referencePage.evaluate(measure,true),actual:await page.evaluate(measure,false)});await referencePage.close();save();
  }
  await evidence.matrix(page,'preset-picker-populated');
  // Real keyboard arrows discover the selected row and the native preview audio plays only after activation.
  for(const width of [320,390,767,768,820,1024,1440]){
   await page.setViewportSize({width,height:width<768?844:900});await radio(f.standard).focus();await page.keyboard.press('ArrowDown');assert.equal(await radio(f.slow).getAttribute('aria-checked'),'true');assert.equal(await radio(f.slow).evaluate(n=>n===document.activeElement),true);
   const bounds=await radio(f.slow).evaluate(n=>{const r=n.getBoundingClientRect(),b=n.closest('.body').getBoundingClientRect();return{top:r.top,bottom:r.bottom,bodyTop:b.top,bodyBottom:b.bottom,document:document.documentElement.scrollWidth,viewport:innerWidth};});assert.ok(bounds.top>=bounds.bodyTop-1&&bounds.bottom<=bounds.bodyBottom+1);assert.ok(bounds.document<=bounds.viewport);receipts.push({kind:'keyboard-radio-scroll',width,...bounds});await sheet().getByRole('checkbox',{name:'设为本书默认',exact:true}).focus();const checkboxBounds=await sheet().getByRole('checkbox').evaluate(n=>{const r=n.getBoundingClientRect(),b=n.closest('.body').getBoundingClientRect();return {top:r.top,bottom:r.bottom,bodyTop:b.top,bodyBottom:b.bottom};});assert.ok(checkboxBounds.top>=checkboxBounds.bodyTop&&checkboxBounds.bottom<=checkboxBounds.bodyBottom);await page.keyboard.press('Tab');const submitButton=sheet().getByRole('button',{name:'加入生成队列',exact:true});assert.equal(await submitButton.evaluate(n=>n===document.activeElement),true);const hit=await submitButton.boundingBox();assert.ok(hit.width>=44&&hit.height>=40);receipts.push({kind:'checkbox-scroll-and-footer-keyboard',width,checkboxBounds,hit});await radio(f.standard).click();
  }
  await page.setViewportSize({width:1440,height:900});
  const demo=sheet().getByRole('button',{name:'试听：温柔女声·标准',exact:true});await key(page,demo);await sheet().getByRole('button',{name:'试听生成中：温柔女声·标准',exact:true}).waitFor();assert.equal(await radio(f.standard).evaluate(n=>n===document.activeElement),true);receipts.push({kind:'pending-native-button-focus-recovery',target:f.standard.id});await until(page,()=>api(page,'GET','/tts/presets'),v=>v.items.find(p=>p.id===f.standard.id).demo?.status==='ready');await demo.waitFor({timeout:30000});await demo.click();await page.waitForFunction(()=>{const a=document.querySelector('audio[data-preview-audio]');return a&&!a.paused&&a.readyState>=2;});await sheet().getByRole('button',{name:'停止试听：温柔女声·标准',exact:true}).click();
  receipts.push({kind:'native-preview',pointer:true,keyboard:true,autoplayFlag:false});checks.push('Four widths have no horizontal overflow; arrow selection scrolls into view without losing focus, and trusted keyboard/pointer preview plays native sound.');save();
  // The fixture's public standard row retains migration-shaped raw {} options.
  // A different ordinary listener must authorize and play its normalized shared clip.
  await api(page,'POST','/admin/users',{username:'ux08-migrated-listener',display_name:'迁移试听合成读者',role:'user',password:'synthetic-migrated-password'});
  const migratedContext=await browser.newContext({viewport:{width:390,height:844},deviceScaleFactor:2,ignoreHTTPSErrors:true}),listener=await migratedContext.newPage();await login(listener,'ux08-migrated-listener','synthetic-migrated-password');await listener.getByLabel('当前密码',{exact:true}).fill('synthetic-migrated-password');await listener.getByLabel('新密码',{exact:true}).fill('synthetic-migrated-changed');await listener.getByLabel('确认新密码',{exact:true}).fill('synthetic-migrated-changed');await listener.getByRole('button',{name:'保存新密码',exact:true}).click();await listener.locator('.library-toolbar').waitFor();
  const normalizedClip=await api(listener,'POST','/tts/demos',{preset_id:f.standard.id});assert.equal(normalizedClip.options.speed,1);assert.equal((await listener.request.get(origin+normalizedClip.file_url,{headers:{Range:'bytes=0-9'}})).status(),206);assert.equal((await listener.request.head(origin+normalizedClip.file_url)).status(),200);
  const migratedBook=await structure(listener,'迁移参数试听合成书');await listener.goto(readUrl(migratedBook));await key(listener,listener.getByRole('button',{name:'生成本节音频',exact:true}));const migratedSheet=listener.getByRole('dialog',{name:'生成本节音频',exact:true});await migratedSheet.getByRole('radiogroup',{name:'选择声音'}).waitFor();await key(listener,migratedSheet.getByRole('button',{name:'试听：温柔女声·标准',exact:true}));await listener.waitForFunction(id=>{const a=document.querySelector('audio[data-preview-audio]');return a&&!a.paused&&a.readyState>=2&&a.src.includes(id);},normalizedClip.id);await listener.screenshot({path:file('migrated-public-options-listener-mobile.png')});receipts.push({kind:'migration-shaped-public-options-shared-listener',clip:normalizedClip.id,options:normalizedClip.options,range:206,head:200,nativeSound:true});await migratedContext.close();
  // Health polling preserves the selected preset; removal never silently switches selection.
  await radio(f.low).click();await mock(page,'xai',{offline:true});await api(page,'POST',`/admin/tts/providers/${f.xai.id}/test`);await page.waitForTimeout(3400);assert.equal(await radio(f.low).getAttribute('aria-checked'),'true');assert.equal(await radio(f.low).getAttribute('aria-disabled'),'true');assert.equal(await sheet().getByRole('button',{name:'加入生成队列',exact:true}).isDisabled(),true);await sheet().getByRole('button',{name:'关闭',exact:true}).first().focus();await page.keyboard.press('Tab');assert.equal(await radio(f.standard).evaluate(n=>n===document.activeElement),true);assert.equal(await radio(f.low).getAttribute('tabindex'),'-1');receipts.push({kind:'offline-selected-online-tab-entry',checked:f.low.id,entry:f.standard.id});
  await mock(page,'xai');await api(page,'POST',`/admin/tts/providers/${f.xai.id}/test`);await page.waitForTimeout(3400);assert.equal(await radio(f.low).getAttribute('aria-checked'),'true');assert.equal(await radio(f.low).getAttribute('aria-disabled'),'false');
  let authSource=await api(page,'GET',`/admin/tts/providers/${f.xai.id}`);await api(page,'PATCH',`/admin/tts/providers/${f.xai.id}`,{secret:'synthetic-wrong-key'},{'If-Match':`"${authSource.version}"`});await api(page,'POST',`/admin/tts/providers/${f.xai.id}/test`);await sheet().getByText('来源密钥无效，请联系管理员',{exact:true}).waitFor({timeout:10000});assert.equal(await radio(f.low).getAttribute('aria-checked'),'true');assert.equal(await radio(f.low).getAttribute('aria-disabled'),'true');receipts.push({kind:'auth-failed-selection-retained',selected:f.low.id});
  authSource=await api(page,'GET',`/admin/tts/providers/${f.xai.id}`);await api(page,'PATCH',`/admin/tts/providers/${f.xai.id}`,{secret:'mock-key'},{'If-Match':`"${authSource.version}"`});await api(page,'POST',`/admin/tts/providers/${f.xai.id}/test`);await until(page,()=>radio(f.low).getAttribute('aria-disabled'),v=>v==='false');
  await radio(f.slow).click();await radio(f.slow).focus();await patch(page,f.slow,{enabled:false});await page.waitForTimeout(3400);assert.equal(await radio(f.slow).count(),0);assert.equal(await sheet().getByRole('radio',{checked:true}).count(),0);await sheet().getByText('所选预设已不可用，请重新选择。').waitFor();assert.equal(await radio(f.standard).evaluate(n=>n===document.activeElement),true);receipts.push({kind:'removed-radio-focus-recovery',target:f.standard.id});await patch(page,f.slow,{enabled:true});await page.waitForTimeout(3400);assert.equal(await radio(f.slow).getAttribute('aria-checked'),'true');
  checks.push('Three second health/removal polling retains still-valid choices and never silently substitutes for an unavailable selection.');save();
  // Older held catalog responses cannot supersede the frozen submission/default-save snapshot.
  const poll=await hold(page,'**/api/v1/tts/presets');await poll.arrival;
  const submit=await hold(page,`**/api/v1/sections/${f.book.section}/generate`,'POST');await key(page,sheet().getByRole('button',{name:'加入生成队列',exact:true}));await submit.arrival;
  assert.equal(await radio(f.standard).getAttribute('aria-disabled'),'true');await page.keyboard.press('Escape');assert.equal(await sheet().count(),1);await poll.release();await submit.release();await sheet().waitFor({state:'hidden'});
  const audio=await until(page,()=>api(page,'GET',`/sections/${f.book.section}/audio`),v=>v.items.length>0);assert.equal(audio.items[0].preset_name,'温柔女声·慢读');assert.equal(audio.items[0].options.speed,0.85);
  await patch(page,f.slow,{name:'慢读更名'});assert.equal((await api(page,'GET',`/sections/${f.book.section}/audio`)).items[0].preset_name,'温柔女声·慢读');checks.push('Held old catalog and accepted submit preserve the frozen preset/options, modal lock, default save and historical preset label after rename.');save();

  // First-read errors settle honestly and offer an explicit reread.
  let failedRead=false;const failPattern='**/api/v1/tts/presets',firstFailure=route=>{if(!failedRead){failedRead=true;return route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成首次读取失败'}})});}return route.continue();};
  await page.goto(readUrl(f.unconfigured));await page.route(failPattern,firstFailure);try{await key(page,page.getByRole('button',{name:'生成本节音频',exact:true}));await sheet().getByRole('button',{name:'重新读取',exact:true}).waitFor();assert.equal(await sheet().getByText('正在读取预设…',{exact:true}).count(),0);assert.equal(await sheet().getByRole('button',{name:'加入生成队列',exact:true}).isEnabled(),false);await key(page,sheet().getByRole('button',{name:'重新读取',exact:true}));await sheet().getByRole('radiogroup',{name:'选择声音'}).waitFor();}finally{await page.unroute(failPattern,firstFailure);}await close();checks.push('Failed first catalogue read settles to an explicit reread without claiming pending or enabling admission.');
  // A held first load is visibly pending and cannot submit.
  const initial=await hold(page,'**/api/v1/tts/presets');await openPending();
  async function openPending(){await page.goto(readUrl(f.unconfigured));await key(page,page.getByRole('button',{name:'生成本节音频',exact:true}));await initial.arrival;await sheet().getByText('正在读取预设…').waitFor();assert.equal(await sheet().getByRole('button',{name:'加入生成队列'}).isDisabled(),true);await initial.release();await sheet().getByRole('radiogroup',{name:'选择声音',exact:true}).waitFor();}
  assert.equal(await radio(f.standard).getAttribute('aria-checked'),'true');await close();
  // Batch shares the picker, preview changes are ordered, submit freezes range and selection.
  await page.goto(origin+`/books/${f.unconfigured.id}`);await key(page,page.getByRole('button',{name:'批量生成',exact:true}));await batch().getByRole('radiogroup',{name:'选择声音',exact:true}).waitFor();await assertOnly(batch());
  const preview=await hold(page,`**/api/v1/books/${f.unconfigured.id}/generate-batch/preview`,'POST');await radio(f.turbo,batch()).click();await preview.arrival;await radio(f.standard,batch()).click();await preview.release();await batch().getByText(/将为 1 节排队/).waitFor();
  const batchSubmit=await hold(page,`**/api/v1/books/${f.unconfigured.id}/generate-batch`,'POST');await key(page,batch().getByRole('button',{name:'加入生成队列',exact:true}));await batchSubmit.arrival;assert.equal(await batch().getByRole('checkbox').isDisabled(),true);assert.equal(await radio(f.turbo,batch()).getAttribute('aria-disabled'),'true');await batchSubmit.release();await batch().waitFor({state:'hidden'});checks.push('Held initial loading and batch preview/submit preserve truthful pending state, current selection, scope/count/skip and frozen admission.');save();
  await require('./ux-08-admission-races.cjs')({page,f,structure,preset,patch,readUrl,checks,receipts,key,hold,save});
  // All-offline is a settled state, distinct from an empty catalogue or pending count.
  let mmCurrent=await api(page,'GET',`/admin/tts/providers/${f.mm.id}`);await api(page,'PATCH',`/admin/tts/providers/${f.mm.id}`,{base_url:'http://mock-tts:8101'},{'If-Match':`"${mmCurrent.version}"`});
  for(const [target,p]of [['minimax',f.mm],['xai',f.xai],['voicestudio',f.vs]]){await mock(page,target,{offline:true});await api(page,'POST',`/admin/tts/providers/${p.id}/test`);}
  await open();await sheet().getByText('声音来源暂不可用，恢复后可以选择。',{exact:true}).waitFor();assert.equal(await sheet().getByRole('button',{name:'加入生成队列',exact:true}).count(),0);await page.screenshot({path:file('single-all-offline.png')});await close();
  await page.goto(origin+`/books/${f.disabledBook.id}`);await page.getByRole('button',{name:'批量生成',exact:true}).click();await batch().getByText('声音来源暂不可用，恢复后可以选择。',{exact:true}).waitFor();assert.equal(await batch().getByText('正在统计要排队的节…',{exact:true}).count(),0);assert.equal(await batch().getByRole('checkbox').count(),0);await page.screenshot({path:file('batch-all-offline.png')});await close(batch());
  for(const [target,p]of [['minimax',f.mm],['xai',f.xai],['voicestudio',f.vs]]){await mock(page,target);await api(page,'POST',`/admin/tts/providers/${p.id}/test`);}
  mmCurrent=await api(page,'GET',`/admin/tts/providers/${f.mm.id}`);await api(page,'PATCH',`/admin/tts/providers/${f.mm.id}`,{base_url:'http://voice-fixture:8101'},{'If-Match':`"${mmCurrent.version}"`});
  await api(page,'POST',`/admin/tts/providers/${f.mm.id}/test`);
  checks.push('Single and batch all-offline states retain their unavailable rows, stop counting and offer Close; they are distinct from an empty catalogue.');save();
  // Empty state is role gated and closes, without exposing legacy selectors.
  const publics=(await api(page,'GET','/tts/presets')).items;
  for(const p of publics)await patch(page,p,{enabled:false});
  await page.goto(readUrl(f.book));await page.getByRole('button',{name:/^(生成本节|生成另一版)$/,exact:true}).click();await sheet().getByText('还没有可用的声音',{exact:true}).waitFor();assert.equal(await sheet().getByRole('link',{name:'去语音来源 ›'}).count(),1);assert.equal(await sheet().getByRole('button',{name:'加入生成队列'}).count(),0);
  await page.setViewportSize({width:390,height:844});await page.emulateMedia({colorScheme:'dark'});const actual=file('generate-empty-390.png');await page.screenshot({path:actual});pairs.push({name:'generate-empty-390',actual,design:'/design/ui-reference/png/generate-empty-390.png',viewport:{width:390,height:844},theme:'dark',caption:'Locked empty-state reference / implementation. Administrator-only navigation is intentionally role gated.'});const emptyReference=await context.newPage();await emptyReference.setViewportSize({width:390,height:844});await emptyReference.goto('http://references:8000/ui-reference/generate.html?state=empty&theme=dark&clean=1');await emptyReference.evaluate(()=>document.fonts.ready);geometry.push({width:390,theme:'dark',state:'empty',reference:await emptyReference.evaluate(measure,true),actual:await page.evaluate(measure,false)});await emptyReference.close();save();await evidence.matrix(page,'preset-picker-empty');await close();
  await page.goto(origin+`/books/${f.disabledBook.id}`);await page.getByRole('button',{name:'批量生成',exact:true}).click();await batch().getByText('还没有可用的声音',{exact:true}).waitFor();assert.equal(await batch().getByText('正在统计要排队的节…',{exact:true}).count(),0);assert.equal(await batch().getByRole('checkbox').count(),0);assert.equal(await batch().getByRole('button',{name:'加入生成队列',exact:true}).count(),0);await page.screenshot({path:file('batch-empty-admin-mobile.png')});await close(batch());
  const userContext=await browser.newContext({viewport:{width:390,height:844},deviceScaleFactor:2,ignoreHTTPSErrors:true}),user=await userContext.newPage();await login(user,'ux08-migrated-listener','synthetic-migrated-changed');await user.locator('.library-toolbar').waitFor();
  const userBook=await structure(user,'普通用户合成书');await user.goto(readUrl(userBook));await key(user,user.getByRole('button',{name:'生成本节音频',exact:true}));const userSheet=user.getByRole('dialog',{name:'生成本节音频'});await userSheet.getByText('还没有可用的声音',{exact:true}).waitFor();assert.equal(await userSheet.getByRole('link').count(),0);await user.screenshot({path:file('ordinary-user-empty-mobile.png')});await user.keyboard.press('Escape');assert.equal(await user.getByRole('button',{name:'生成本节音频',exact:true}).evaluate(n=>n===document.activeElement),true);
  const denied=await user.request.get(origin+`/api/v1/books/${f.privateBook.id}/tts-defaults`);assert.equal(denied.status(),404);for(const p of publics)await patch(page,p,{enabled:true});
  await key(user,user.getByRole('button',{name:'生成本节音频',exact:true}));await userSheet.getByRole('radiogroup',{name:'选择声音'}).waitFor();assert.equal(await userSheet.getByRole('link').count(),0);const ur=userSheet.locator('.preset-picker [role=radio]');await ur.first().focus();await user.keyboard.press('ArrowDown');assert.equal(await ur.nth(1).evaluate(n=>n===document.activeElement),true);assert.equal(await ur.first().locator('button').count(),0);
  const up=userSheet.getByRole('button',{name:'试听：温柔女声·标准',exact:true});await key(user,up);await user.waitForFunction(()=>{const a=document.querySelector('audio[data-preview-audio]');return a&&!a.paused&&a.readyState>=2;});await userSheet.getByRole('button',{name:'停止试听：温柔女声·标准',exact:true}).click();await user.screenshot({path:file('ordinary-user-populated-mobile.png')});receipts.push({kind:'ordinary-user-populated-mobile',adminLinks:0,siblingAudition:true,keyboard:true,nativeSound:true});await user.keyboard.press('Escape');
  await userContext.close();checks.push('Administrator and ordinary-user empty states are distinct; mobile Escape restores the trigger; another owner cannot read the private default.');
  for(const p of publics)await patch(page,p,{enabled:true});await mock(page,'voicestudio');await api(page,'POST',`/admin/tts/providers/${f.vs.id}/test`);
  fs.writeFileSync(file('requests.json'),JSON.stringify(requests,null,2));save();assert.deepEqual(pageErrors,[]);fs.writeFileSync(file('browser-errors.json'),JSON.stringify(pageErrors));await evidence.finish();await compare(browser,pairs);fs.writeFileSync(file('manifest.json'),JSON.stringify(pairs,null,2));console.log('UX-08 pinned Thorium checks passed');
 }catch(error){save();if(page){await page.screenshot({path:file('failure.png')}).catch(()=>{});fs.writeFileSync(file('failure.txt'),await page.locator('body').innerText().catch(()=>''));}throw error;}finally{try{await Promise.all([...heldRoutes].map(h=>h.release()));}finally{await browser.close();}}
})().catch(error=>{console.error(error.stack);process.exit(1);});
