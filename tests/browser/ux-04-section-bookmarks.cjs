const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core');
const {executablePath,compare}=require('./design-compare.cjs');
const {api,login,origin,out}=require('./tts-09-support.cjs');
const {restorationEdges}=require('./ux-04-restoration-edges.cjs');
const {historyRevisionProof}=require('./ux-04-history.cjs');
const {interactionProof,rapidProof}=require('./ux-04-interactions.cjs');
const {bookmarkContrast}=require('./ux-04-contrast.cjs');
const {headerActions}=require('./ux-04-header-actions.cjs');
const checks=[],pairs=[];
function log(name,details={}){checks.push({name,details});fs.writeFileSync(path.join(out,'ux04-checks.json'),JSON.stringify(checks,null,2));console.log('PASS',name);}
const deferred=()=>{let resolve;const promise=new Promise(r=>resolve=r);return {promise,resolve,wait:()=>new Promise((done,reject)=>{const timer=setTimeout(()=>reject(Error('Held request was not observed within 15 seconds')),15000);promise.then(value=>{clearTimeout(timer);done(value);});})};};
async function routeVisit(page,href){await page.evaluate(href=>{const a=document.createElement('a');a.href=href;document.body.append(a);a.click();a.remove();},href);}
async function revisionHolds(page,s,url,oldRevision){
 for(const kind of ['create','note','delete'])for(const staleLast of [false,true]){
  await page.goto(url);await page.locator('.p0-body').waitFor();await page.getByRole('radio',{name:/^书签 /}).check();await page.locator('.section-bookmarks-list li').first().waitFor();
  const marker=await api(page,'POST','/bookmarks',{section_id:s.id,revision_id:s.current_revision.id,char_offset:1});
  // Reload so this dedicated synthetic marker is a real UI action target.
  await page.reload();await page.locator(`[data-bookmark-id="${marker.id}"]`).waitFor();
  const writeSeen=deferred(),writeGate=deferred(),writeDone=deferred(),readSeen=deferred(),readGate=deferred();let heldReads=0,writes=0;
  const mutation=async route=>{if(route.request().method()===(kind==='create'?'POST':kind==='note'?'PATCH':'DELETE')){writes++;writeSeen.resolve();await writeGate.promise;const response=await route.fetch();await route.fulfill({response});writeDone.resolve();}else await route.continue();};
  await page.route(kind==='create'?'**/api/v1/bookmarks':`**/api/v1/bookmarks/${marker.id}`,mutation);
  const read=async route=>{const response=await route.fetch();heldReads++;readSeen.resolve();await readGate.promise;await route.fulfill({response}).catch(()=>{});};
  try{
   if(kind==='create')await page.getByRole('button',{name:'添加书签',exact:true}).click();
   else{await page.locator(`[data-bookmark-id="${marker.id}"]`).getByRole('button',{name:'书签操作：编辑备注、删除'}).click();await page.getByRole('menuitem',{name:kind==='note'?'编辑备注':'删除书签',exact:true}).click();if(kind==='note'){await page.getByLabel('备注',{exact:true}).fill('跨版本备注');await page.getByRole('button',{name:'保存备注'}).click();}}
   await writeSeen.wait();await page.route('**/api/v1/bookmarks?**',read);
   await routeVisit(page,url+`?revision=${oldRevision}`);await readSeen.wait();await page.getByText('第 1 版正文',{exact:true}).waitFor();
   assert.equal(await page.getByRole('button',{name:'添加书签',exact:true}).isDisabled(),true);
   // Admission must remain closed even before the held server mutation commits.
   await page.evaluate(()=>{document.querySelector('button[aria-label="添加书签"]')?.click();});assert.equal(writes,1);
   await page.unroute('**/api/v1/bookmarks?**',read);
   if(!staleLast){readGate.resolve();await page.waitForTimeout(60);}
   writeGate.resolve();await writeDone.wait();
   const expected=(await api(page,'GET',`/bookmarks?section_id=${s.id}&order=position`)).items;
   await page.waitForFunction(ids=>{const actual=[...document.querySelectorAll('.section-reader-side [data-bookmark-id]')].map(n=>n.dataset.bookmarkId);return JSON.stringify(actual)===JSON.stringify(ids);},expected.map(b=>b.id));
   readGate.resolve();await page.waitForTimeout(80);
   assert.deepEqual(await page.locator('.section-reader-side [data-bookmark-id]').evaluateAll(ns=>ns.map(n=>n.dataset.bookmarkId)),expected.map(b=>b.id));
   assert.equal(await page.getByRole('dialog',{name:'书签已添加',exact:true}).count(),0);assert.equal(await page.getByRole('dialog',{name:'编辑备注',exact:true}).count(),0);assert.equal(writes,1);
   if(kind==='note')assert.equal(expected.find(b=>b.id===marker.id).note,'跨版本备注');if(kind==='delete')assert.ok(!expected.some(b=>b.id===marker.id));
   log(`held-${kind}-revision-stale-last-${staleLast}`,{heldReads,writes,ids:expected.map(b=>b.id)});
  }finally{writeGate.resolve();readGate.resolve();await page.unroute('**/api/v1/bookmarks?**',read);await page.unroute(kind==='create'?'**/api/v1/bookmarks':`**/api/v1/bookmarks/${marker.id}`,mutation);}
 }
}
async function historyProof(page,url,width,first,third){
 await page.goto(url);await page.locator('.p0-body').waitFor();await page.emulateMedia({reducedMotion:'reduce'});
 await page.locator('.section-main').evaluate(n=>{window.__ux04Jumps=0;n.addEventListener('taleshelf:bookmark-jump',()=>window.__ux04Jumps++);});
 const open=async()=>{if(width>=1024)await page.getByRole('radio',{name:/^书签 /}).check();else await page.getByRole('button',{name:/^本节书签（/}).click();};
 const link=id=>page.locator(`${width>=1024?'.section-reader-side':'.section-bookmarks-sheet[open]'} [data-bookmark-id="${id}"]>a`);
 const docScroll=()=>page.locator('.section-main').evaluate(n=>getComputedStyle(n).overflowY==='visible');
 const scroll=async()=> (await docScroll()) ? page.evaluate(()=>window.scrollY) : page.locator('.section-main').evaluate(n=>n.scrollTop);
 const setScroll=async y=> (await docScroll()) ? page.evaluate(y=>window.scrollTo(0,y),y) : page.locator('.section-main').evaluate((n,y)=>n.scrollTop=y,y);
 const waitScroll=y=>page.waitForFunction(y=>{const m=document.querySelector('.section-main');const cur=getComputedStyle(m).overflowY==='visible'?window.scrollY:m.scrollTop;return Math.abs(cur-y)<1;},y);
 await setScroll(180);await open();await link(first.id).press('Enter');await page.locator('.bookmark-flash').waitFor();await page.waitForTimeout(30);assert.equal(await page.evaluate(()=>window.__ux04Jumps),1);
 await setScroll(600);const manualA=await scroll();await open();const source=await link(third.id).getAttribute('id');await link(third.id).press('Enter');await page.locator('.bookmark-flash').waitFor();
 await page.waitForTimeout(30);assert.equal(await page.evaluate(()=>window.__ux04Jumps),2);await setScroll(900);const manualB=await scroll();await page.goBack();await waitScroll(manualA);assert.equal(await page.locator('.bookmark-flash').count(),0);
 if(width>=1024)assert.equal(await page.locator(`#${source}`).evaluate(n=>n===document.activeElement),true);else{assert.equal(await page.getByRole('dialog',{name:'本节书签',exact:true}).count(),0);assert.equal(await page.locator('#main').evaluate(n=>n===document.activeElement),true);}
 await page.goBack();await page.waitForFunction(()=>location.search==='');await waitScroll(180);
 await page.goForward();await waitScroll(manualA);await page.goForward();await waitScroll(manualB);
 assert.equal(await page.evaluate(()=>window.__ux04Jumps),2,'Back/Forward must not jump again');await open();await link(third.id).press('Enter');await page.locator('.bookmark-flash').waitFor();assert.equal(await page.locator('.bookmark-flash').evaluate(n=>n===document.activeElement),true);await page.waitForTimeout(30);assert.equal(await page.evaluate(()=>window.__ux04Jumps),3,'same URL reactivation has exactly one jump');
 // A new committed route cancels the outgoing highlight immediately.
 await routeVisit(page,'/bookmarks');await page.getByRole('heading',{name:'书签',exact:true}).waitFor();await page.waitForTimeout(1300);assert.equal(await page.locator('.bookmark-flash').count(),0);log(`back-forward-offsetless-anchored-reactivation-${width}`,{manualA,manualB});
}
async function remountProof(page,s,url,otherUrl){
 await page.goto(url);await page.locator('.p0-body').waitFor();await page.getByRole('radio',{name:/^书签 /}).check();await page.locator('.section-reader-side [data-bookmark-id]').first().waitFor();
 const seen=deferred(),gate=deferred(),done=deferred();let writes=0;
 const hold=async route=>{writes++;seen.resolve();await gate.promise;const response=await route.fetch();await route.fulfill({response});done.resolve();};await page.route('**/api/v1/bookmarks',hold);
 try{
  await page.getByRole('button',{name:'添加书签',exact:true}).click();await seen.wait();
  await routeVisit(page,otherUrl);await page.locator('.section-bookmarks-empty').waitFor();assert.equal(await page.locator('.section-reader-side [data-bookmark-id]').count(),0);assert.equal(await page.getByRole('button',{name:'添加书签',exact:true}).isDisabled(),false);
  await routeVisit(page,url);await page.locator('.section-reader-side [data-bookmark-id]').first().waitFor();const before=(await api(page,'GET',`/bookmarks?section_id=${s.id}&order=position`)).items;
  assert.equal(await page.getByRole('button',{name:'添加书签',exact:true}).isDisabled(),true);assert.equal(await page.locator('.section-reader-side [data-bookmark-id]').count(),before.length);
  await page.getByRole('button',{name:'为第 2 段添加书签',exact:true}).press('Enter');assert.equal(writes,1);
  gate.resolve();await done.wait();const after=(await api(page,'GET',`/bookmarks?section_id=${s.id}&order=position`)).items;assert.equal(after.length,before.length+1);
  await page.waitForFunction(ids=>JSON.stringify([...document.querySelectorAll('.section-reader-side [data-bookmark-id]')].map(n=>n.dataset.bookmarkId))===JSON.stringify(ids),after.map(b=>b.id));
  assert.equal(await page.getByRole('dialog',{name:'书签已添加'}).count(),0);assert.equal(await page.getByRole('button',{name:'添加书签',exact:true}).isDisabled(),false);log('held-create-A-B-A-remount-settles-current-owner',{writes,before:before.length,after:after.length});
 }finally{gate.resolve();await page.unroute('**/api/v1/bookmarks',hold);}
}
async function entryProof(page,url,width){
 await page.goto(url);await page.locator('.p0-body').waitFor();
 if(width>=1024)await page.getByRole('radio',{name:'音频',exact:true}).check();
 const add=page.getByRole('button',{name:'添加书签',exact:true});
 let attempts=0;const fail=async route=>{if(route.request().method()==='POST'){attempts++;await route.fulfill({status:attempts===1?409:422,contentType:'application/json',body:JSON.stringify({error:{code:attempts===1?'VERSION_MISMATCH':'VALIDATION_FAILED',message:attempts===1?'资料已更新，请刷新后重试。':'请检查输入内容。'}})});}else await route.continue();};
 await page.route('**/api/v1/bookmarks',fail);
 for(const source of ['header','gutter']){if(source==='gutter'&&width>=1024)await page.getByRole('button',{name:'本节音频面板',exact:true}).click();if(source==='header')await add.click();else await page.getByRole('button',{name:'为第 2 段添加书签',exact:true}).press('Enter');await page.locator('.section-main [role="alert"]').filter({hasText:source==='header'?'资料已更新，请刷新后重试。':'请检查输入内容。'}).waitFor();assert.equal(attempts,source==='header'?1:2);assert.equal(await page.getByRole('alert').count(),1);assert.equal(await add.isDisabled(),false);log(`visible-announced-${source}-create-failure-${width}`,{attempts});}
 await page.unroute('**/api/v1/bookmarks',fail);
 // Hold the real response after commit: source remains eligible, then user moves on.
 for(const moved of [false,true]){
  const seen=deferred(),gate=deferred();const held=async route=>{const response=await route.fetch();seen.resolve();await gate.promise;await route.fulfill({response});};await page.route('**/api/v1/bookmarks',held);
  try{await add.click();await seen.wait();if(moved)await page.getByRole('button',{name:'阅读设置',exact:true}).click();gate.resolve();if(moved){await page.getByRole('dialog',{name:'阅读设置',exact:true}).waitFor();await page.waitForTimeout(150);assert.equal(await page.getByRole('dialog',{name:'书签已添加'}).count(),0);await page.keyboard.press('Escape');}else{await page.getByRole('dialog',{name:'书签已添加'}).waitFor();await page.keyboard.press('Escape');assert.equal(await add.evaluate(n=>n===document.activeElement),true);}log(`delayed-create-source-eligible-${!moved}-${width}`);}finally{gate.resolve();await page.unroute('**/api/v1/bookmarks',held);}
 }
 if(width>=1024){if(!await page.getByRole('radio',{name:/^书签 /}).count())await page.getByRole('button',{name:'本节音频面板',exact:true}).click();await page.getByRole('radio',{name:/^书签 /}).check();}else await page.getByRole('button',{name:/^本节书签（/}).click();
 const listAdd=page.locator(`${width>=1024?'.section-reader-side':'.section-bookmarks-sheet[open]'} .section-bookmarks-add`),created=deferred(),createGate=deferred();
 const holdCreate=async route=>{const response=await route.fetch();created.resolve();await createGate.promise;await route.fulfill({response});};await page.route('**/api/v1/bookmarks',holdCreate);
 try{await listAdd.click();await created.wait();createGate.resolve();const note=page.getByRole('dialog',{name:'书签已添加'});await note.waitFor();await note.getByLabel('备注',{exact:true}).fill('延迟保存备注');
  const saved=deferred(),saveGate=deferred(),holdSave=async route=>{if(route.request().method()==='PATCH'){const response=await route.fetch();saved.resolve();await saveGate.promise;await route.fulfill({response});}else await route.continue();};await page.route('**/api/v1/bookmarks/*',holdSave);
  try{await note.getByRole('button',{name:'保存备注'}).click();await saved.wait();await page.keyboard.press('Tab');assert.equal(await note.evaluate(n=>n.contains(document.activeElement)),true);await page.keyboard.press('Shift+Tab');assert.equal(await note.evaluate(n=>n.contains(document.activeElement)),true);saveGate.resolve();await note.waitFor({state:'hidden'});assert.equal(await listAdd.evaluate(n=>n===document.activeElement),true);}finally{saveGate.resolve();await page.unroute('**/api/v1/bookmarks/*',holdSave);}
  log(`delayed-nested-note-save-trap-return-source-${width}`);
 }finally{createGate.resolve();await page.unroute('**/api/v1/bookmarks',holdCreate);}
 if(width<1024)await page.keyboard.press('Escape');
 if(width<1024){await page.getByRole('button',{name:/^本节书签（/}).click();await page.setViewportSize({width:1100,height:900});await page.getByRole('dialog',{name:'本节书签',exact:true}).waitFor({state:'hidden'});assert.equal(await page.locator('#main').evaluate(n=>n===document.activeElement),true);await page.setViewportSize({width,height:width<=390?844:900});log(`resize-hidden-opener-fallback-${width}`);}
}
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage','--autoplay-policy=no-user-gesture-required']});assert.equal(browser.version(),'138.0.7204.303');
 let page;
 try{for(const width of [1440,768,390,320]){
  const context=await browser.newContext({viewport:{width,height:width<=390?844:900},deviceScaleFactor:2,colorScheme:'dark',ignoreHTTPSErrors:true});page=await context.newPage();page.setDefaultTimeout(10000);const errors=[];page.on('pageerror',e=>errors.push(e.message));await login(page);await page.locator(".library-toolbar").waitFor();
  let b=await api(page,'POST','/books',{title:'退潮后的邮局',author:'林舟'});b=await api(page,'POST',`/books/${b.id}/chapters`,{title:'第一章　最后一班渡船'},{'If-Match':`"${b.version}"`});const chapter=b.chapters[0];
  const text=['她把每把椅子都收进柜台后面，才发现投信口下方夹着一封信。信封上没有邮票，只有一行用蓝墨水写的地址：西堤旧灯塔，许长水收。','信封背面另有一行小字：“请在明早六点前送到。过了六点，请退回，不必再找。”她把信举到灯下，纸很薄，能看见里面折了三折。','外婆从不让她拆别人的信。她想了想，把信放进外套内侧的口袋，扣上扣子，又去后屋找手电筒。电池还剩一半，光照在墙上，像一圈退潮后的水痕。',...Array.from({length:25},(_,i)=>`窗外的风比傍晚更紧了。第 ${i+4} 段，码头那边传来铁链碰撞的声音。她看了看墙上的钟：九点四十。离六点还有八个多小时，足够走到西堤，也足够后悔。`)].join('\n');
  let s=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'二、没有邮票的信',text},{'If-Match':`"${chapter.version}"`});
  const old=await api(page,'POST','/bookmarks',{section_id:s.id,revision_id:s.current_revision.id,char_offset:Array.from(text).length-25});
  s=await api(page,'POST',`/sections/${s.id}/revisions`,{base_revision_id:s.current_revision.id,text:text+'\n新的结尾。'});
  const url=`${origin}/books/${b.id}/chapters/${chapter.id}/sections/${s.id}`;
  const create=offset=>api(page,'POST','/bookmarks',{section_id:s.id,revision_id:s.current_revision.id,char_offset:offset});
  const first=await create(0),thirdOffset=Array.from(text.split('\n').slice(0,2).join('\n')).length+1,third=await create(thirdOffset+5);
  await api(page,'PATCH',`/bookmarks/${third.id}`,{note:'这里的伏笔后面要回看'});
  await page.goto(url);await page.locator('.p0-body').waitFor();await page.getByText('3 个书签',{exact:true}).waitFor();
  await headerActions(page,url,s,width,log);
  const opener=()=>page.getByRole('button',{name:/^本节书签（/});
  const panel=()=>width>=1024?page.getByRole('complementary',{name:'本节侧栏'}):page.getByRole('dialog',{name:'本节书签',exact:true});
  const open=async()=>{if(width>=1024){await page.getByRole('radio',{name:'音频',exact:true}).check();await page.getByRole('radio',{name:'音频',exact:true}).press('ArrowRight');await page.getByRole('radio',{name:'书签 3',exact:true}).waitFor();}else await opener().click();};
  await open();await panel().locator('[data-bookmark-id]').last().waitFor();assert.equal(await panel().locator('[data-bookmark-id]').count(),3);
  const ids=await panel().locator('[data-bookmark-id]').evaluateAll(ns=>ns.map(n=>n.dataset.bookmarkId));assert.deepEqual(ids,[first.id,third.id,old.id]);
  log(`position-list-${width}`,{ids});
  async function shot(name,reference,theme='dark'){
   await page.evaluate(t=>{document.documentElement.dataset.preferenceTheme=t;window.dispatchEvent(new Event('taleshelf:theme'));},theme);await page.evaluate(()=>document.fonts.ready);
   if(width>=1024&&name!=='empty')await page.locator('.section-main h1').click();const actual=path.join(out,`${name}-${width}-${theme}.png`);await page.screenshot({path:actual});pairs.push({name:`${name}-${width}-${theme}`,actual,design:`/design/ui-reference/png/${reference}`,viewport:page.viewportSize(),theme,caption:'Locked UX-04 reference and synthetic implementation. Existing reader/audio controls retained; contextual content and chapter count differ. Targets use 44px.'});
  }
  if(width===1440){await shot('list','section-bookmarks-1440.png');await shot('list','section-bookmarks-1440-light.png','light');}if(width===390)await shot('sheet','section-bookmarks-390.png');
  for(const theme of ['dark','light']){await page.evaluate(t=>{document.documentElement.dataset.preferenceTheme=t;window.dispatchEvent(new Event('taleshelf:theme'));},theme);assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);const sizes=await panel().locator('button,a[href],input').evaluateAll(ns=>ns.filter(n=>n.getClientRects().length&&!n.closest('[popover]')).map(n=>({label:n.getAttribute('aria-label')||n.textContent,w:n.getBoundingClientRect().width,h:n.getBoundingClientRect().height})));assert.deepEqual(sizes.filter(n=>n.w<43.5||n.h<43.5),[]);
   const geometry=await page.evaluate(()=>Object.fromEntries(['.p0-header','.section-main','.section-main h1','.p0-body p','.section-reader-side','.section-reader-tabs .ts-segmented','.section-bookmarks-sheet[open]','.section-bookmarks-sheet[open] .section-bookmarks-list','.section-bookmarks-add','.section-bookmarks-all','.section-bookmarks-sheet[open] .sheet-sub'].map(selector=>{const n=[...document.querySelectorAll(selector)].find(n=>n.getClientRects().length);return [selector,n?{...n.getBoundingClientRect().toJSON(),opacity:getComputedStyle(n).opacity,background:getComputedStyle(n).backgroundColor,color:getComputedStyle(n).color,borderRadius:getComputedStyle(n).borderRadius,fontSize:getComputedStyle(n).fontSize,fontFamily:getComputedStyle(n).fontFamily,overflow:n.scrollWidth>n.clientWidth}:null];})));fs.writeFileSync(path.join(out,`geometry-${width}-${theme}.json`),JSON.stringify({geometry,sizes},null,2));if(width<1024)await page.screenshot({path:path.join(out,`sheet-${width}-${theme}-geometry.png`)});await panel().locator('.section-bookmarks-add').focus();await page.keyboard.press('Tab');await page.keyboard.press('Shift+Tab');if(width===320)await page.screenshot({path:path.join(out,`sheet-${width}-${theme}-keyboard-focus.png`)});await bookmarkContrast(page,panel(),width,theme);log(`computed-bookmark-contrast-${width}-${theme}`);
  }
  const all=panel().getByRole('link',{name:'查看全部书签 ›',exact:true});await all.focus();assert.equal(await all.evaluate(n=>{const r=n.getBoundingClientRect(),hit=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2);return n===document.activeElement&&(hit===n||n.contains(hit));}),true);if(width>=1024){await panel().locator("[data-bookmark-id]>a").first().focus();await page.keyboard.press("Shift+Tab");}else await page.keyboard.press("Tab");assert.equal(await panel().getByRole('button',{name:'在当前位置加书签',exact:true}).evaluate(n=>{const r=n.getBoundingClientRect(),hit=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2);return n===document.activeElement&&(hit===n||n.contains(hit))&&getComputedStyle(n).outlineStyle!=='none';}),true);assert.equal(await panel().evaluate(n=>getComputedStyle(n).opacity),'1');await panel().locator('.section-bookmarks-list').evaluate(n=>n.scrollTop=0);log(`global-link-add-hit-focus-opacity-${width}`);
  if(width<1024){const rect=await panel().boundingBox();assert.ok(Math.abs(rect.y+rect.height-page.viewportSize().height)<1);await page.keyboard.press('Escape');assert.equal(await opener().evaluate(n=>n===document.activeElement),true);await opener().click();}
  await page.emulateMedia({reducedMotion:'reduce'});await panel().locator(`[data-bookmark-id="${third.id}"]>a`).press('Enter');await page.locator('p.bookmark-flash').waitFor();assert.equal(await page.locator('p.bookmark-flash').getAttribute('data-start'),String(thirdOffset));assert.equal(await page.locator('p.bookmark-flash').evaluate(n=>n===document.activeElement),true);assert.equal(await page.locator('p.bookmark-flash').evaluate(n=>{const m=document.querySelector('.section-main');const top=getComputedStyle(m).overflowY==='visible'?(document.querySelector('.p0-header')?.getBoundingClientRect().bottom??0):m.getBoundingClientRect().top;return n.getBoundingClientRect().top>=top;}),true);await page.waitForTimeout(1300);assert.equal(await page.locator('p.bookmark-flash').count(),0);log(`jump-focus-highlight-${width}`);
  if(width<1024)await opener().click();
  await panel().locator(`[data-bookmark-id="${third.id}"].on`).waitFor();
  await panel().locator(`[data-bookmark-id="${third.id}"]`).getByRole('button',{name:'书签操作：编辑备注、删除'}).press('Enter');await page.getByRole('menuitem',{name:'编辑备注',exact:true}).press('Enter');
  const edit=page.getByRole('dialog',{name:'编辑备注',exact:true});await edit.getByLabel('备注',{exact:true}).fill('编辑后备注');await edit.getByRole('button',{name:'保存备注'}).click();await panel().getByText('备注：编辑后备注',{exact:true}).waitFor();assert.equal(await panel().locator(`[data-bookmark-id="${third.id}"]`).getByRole('button',{name:'书签操作：编辑备注、删除'}).evaluate(n=>n===document.activeElement),true);
  await panel().locator(`[data-bookmark-id="${third.id}"]`).getByRole('button',{name:'书签操作：编辑备注、删除'}).click();await page.getByRole('menuitem',{name:'删除书签',exact:true}).click();await page.getByText('2 个书签',{exact:true}).waitFor();await page.waitForFunction(()=>document.activeElement?.classList.contains('section-bookmarks-add'));assert.equal(await page.locator(`p[data-start="${thirdOffset}"]`).getAttribute('data-has-bookmark'),'false');log(`authoritative-edit-delete-mark-count-${width}`);
  await panel().locator(`[data-bookmark-id="${old.id}"]>a`).click();await page.locator('#bookmark-revision').waitFor();assert.equal(await page.locator('#main').evaluate(n=>n===document.activeElement),true);await page.locator('#bookmark-revision').getByRole('link',{name:'查看第 1 版',exact:true}).click();await page.getByText('第 1 版正文',{exact:true}).waitFor();await page.locator('.reading-anchor').waitFor();await page.goto(url);await page.locator('.p0-body').waitFor();log(`old-revision-banner-${width}`);
  const expected=await page.locator('p[data-start]').nth(1).evaluate(p=>{const node=p.querySelector('.reading-paragraph-text').firstChild,range=document.createRange();range.setStart(node,3);range.setEnd(node,6);getSelection().removeAllRanges();getSelection().addRange(range);return Number(p.dataset.start)+3;});
  await page.getByRole('button',{name:'添加书签',exact:true}).click();await page.getByRole('dialog',{name:'书签已添加'}).waitFor();await page.keyboard.press('Escape');assert.equal(await page.getByRole('button',{name:'添加书签',exact:true}).evaluate(n=>n===document.activeElement),true);await page.getByText('3 个书签',{exact:true}).waitFor();assert.ok((await api(page,'GET',`/bookmarks?section_id=${s.id}&order=position`)).items.some(m=>m.char_offset===expected));log(`selected-text-add-${width}`);
  await page.locator('.section-main').evaluate(main=>{if(getComputedStyle(main).overflowY==='visible')window.scrollTo(0,650);else main.scrollTop=650;});const visible=await page.locator('.p0-body').evaluate(root=>{const m=root.closest('.section-main');const top=getComputedStyle(m).overflowY==='visible'?(document.querySelector('.p0-header')?.getBoundingClientRect().bottom??0):m.getBoundingClientRect().top;return Number([...root.querySelectorAll('p[data-start]')].find(p=>p.getBoundingClientRect().bottom>top).dataset.start);});
  if(width<1024)await opener().click();else await page.getByRole('radio',{name:/^书签 /}).check();await panel().getByRole('button',{name:'在当前位置加书签',exact:true}).click();await page.getByRole('dialog',{name:'书签已添加'}).waitFor();await page.keyboard.press('Escape');assert.equal(await panel().getByRole('button',{name:'在当前位置加书签',exact:true}).evaluate(n=>n===document.activeElement),true);await page.getByText('4 个书签',{exact:true}).waitFor();assert.ok((await api(page,'GET',`/bookmarks?section_id=${s.id}&order=position`)).items.some(m=>m.char_offset===visible));log(`visible-paragraph-add-${width}`);
  if(width<1024)await page.keyboard.press('Escape');
  // Network failure and stale async read are synthetic transport paths against isolated data.
  await page.route('**/api/v1/bookmarks?**',async route=>{await route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'书签暂时不可用'}})});});
  await page.goto(url);await page.locator('.p0-body').waitFor();if(width<1024)await opener().click();else await page.getByRole('radio',{name:/^书签 /}).check();await panel().getByRole('alert').waitFor();for(const theme of ['dark','light']){await page.evaluate(t=>{document.documentElement.dataset.preferenceTheme=t;window.dispatchEvent(new Event('taleshelf:theme'));},theme);await bookmarkContrast(page,panel(),width,theme,'alert');const retry=panel().getByRole('button',{name:'重新读取',exact:true});await retry.focus();await page.keyboard.press('Tab');await page.keyboard.press('Shift+Tab');assert.equal(await retry.evaluate(n=>n===document.activeElement&&n.matches(':focus-visible')),true);await bookmarkContrast(page,panel(),width,theme,'alert-keyboard');}await page.screenshot({path:path.join(out,`error-${width}.png`)});await page.unroute('**/api/v1/bookmarks?**');await panel().getByRole('button',{name:'重新读取',exact:true}).click();await panel().locator('[data-bookmark-id]').first().waitFor();
  const fresh=await api(page,'GET',`/books/${b.id}`);const other=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'空白书签节',text:'另一节正文。'},{'If-Match':`"${fresh.chapters[0].version}"`});
  let release,held;const ready=new Promise(r=>held=r),gate=new Promise(r=>release=r);
  await page.route('**/api/v1/bookmarks?**',async route=>{const response=await route.fetch();held();await gate;await route.fulfill({response}).catch(()=>{});});
  try{await page.goto(url);await ready;await page.locator('.p0-body').waitFor();if(width<1024)await opener().click();else await page.getByRole('radio',{name:/^书签 /}).check();await panel().getByRole('status').waitFor();await page.screenshot({path:path.join(out,`loading-${width}.png`)});await page.unroute('**/api/v1/bookmarks?**');await page.goto(`${origin}/books/${b.id}/chapters/${chapter.id}/sections/${other.id}`);release();await page.locator('.p0-body').waitFor();if(width<1024)await opener().click();else await page.getByRole('radio',{name:/^书签 /}).check();await panel().getByText('这一节还没有书签。',{exact:false}).waitFor();assert.equal(await panel().locator('[data-bookmark-id]').count(),0);}finally{release();await page.unroute('**/api/v1/bookmarks?**');}
  if(width===1440)await shot('empty','section-bookmarks-empty-1440.png');log(`error-retry-loading-stale-empty-${width}`);
  if(width<1024)await page.keyboard.press('Escape');await page.getByRole('button',{name:'本节音频面板',exact:true}).click();if(width<1024){await page.getByRole('dialog',{name:'本节音频',exact:true}).waitFor();await page.keyboard.press('Escape');}else{await page.getByRole('button',{name:'本节音频面板',exact:true}).click();await page.getByRole('radio',{name:'音频',exact:true}).check();assert.equal(await page.getByText('这一节还没有音频',{exact:true}).isVisible(),true);}log(`audio-actions-retained-${width}`);
  const historyMarks=(await api(page,"GET",`/bookmarks?section_id=${s.id}&order=position`)).items.filter(b=>b.is_current_revision);await historyProof(page,url,width,historyMarks[0],historyMarks.at(-1));await entryProof(page,url,width);if(width===1440){await rapidProof(page,url,historyMarks[0],historyMarks.at(-1),old,s.current_revision.id,log);await historyRevisionProof(page,log);await restorationEdges(page,log);await revisionHolds(page,s,url,old.revision_id);await remountProof(page,s,url,`${origin}/books/${b.id}/chapters/${chapter.id}/sections/${other.id}`);}await interactionProof(page,url,width,log);
  assert.deepEqual(errors,[]);await context.close();
 }
 await compare(browser,pairs);fs.writeFileSync(path.join(out,'ux04-pairs.json'),JSON.stringify(pairs,null,2));
 }catch(e){if(page){await page.screenshot({path:path.join(out,'ux04-failure.png')}).catch(()=>{});fs.writeFileSync(path.join(out,'ux04-failure.txt'),e.stack+'\n'+await page.locator('body').innerText().catch(()=>''));}throw e;}finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
