const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
module.exports=async function({page,api,origin,out,pass}){
 const records=[],errors=[],onError=error=>errors.push(String(error));page.on('pageerror',onError);
 const bounded=p=>Promise.race([p,new Promise((_,reject)=>{const timer=setTimeout(()=>reject(Error('Held directory lifecycle response timed out')),20000);timer.unref();})]);
 const rendered=()=>page.locator('[data-chapter-block]').evaluateAll(ns=>ns.map(n=>({id:n.dataset.dropId,items:[...n.querySelectorAll('.p0-srow')].map(s=>s.dataset.dropId)})));
 const grouping=b=>b.chapters.map(c=>({id:c.id,items:c.sections.map(s=>s.id)}));
 const enter=async()=>{await page.locator('.p0-actions button[aria-haspopup=menu]').click();await page.getByRole('menuitem',{name:'调整顺序',exact:true}).click();await page.getByRole('region',{name:'调整顺序',exact:true}).waitFor();};
 const idle=()=>page.waitForFunction(()=>document.querySelector('.book-reorder-bar')?!document.querySelector('.p0-handle:disabled'):!document.querySelector('.p0-actions button:disabled'));
 async function fixture(name){
  await page.goto('about:blank');let b=await api(page,'POST','/books',{title:name});
  for(let i=0;i<3;i++)b=await api(page,'POST',`/books/${b.id}/chapters`,{title:`生命周期章 ${i}`},{'If-Match':`"${b.version}"`});
  let s;
  for(let i=0;i<3;i++){const c=(await api(page,'GET',`/books/${b.id}`)).chapters[0],created=await api(page,'POST',`/chapters/${c.id}/sections`,{title:`生命周期节 ${i}`,text:'隔离合成正文'.repeat(20)},{'If-Match':`"${c.version}"`});if(i===0)s=created;}
  b=await api(page,'GET',`/books/${b.id}`);
  await api(page,'PUT',`/books/${b.id}/reading-progress`,{section_id:s.id,revision_id:s.current_revision.id,char_offset:1,client_ts_ms:Date.now()+1000});
  await page.goto(origin+'/books/'+b.id);await page.getByRole('link',{name:'继续阅读 · '+s.title,exact:true}).waitFor();return {b,s};
 }
 for(const kind of ['chapter','section'])for(const remote of ['permutation','removal']){
  const {b:before,s}=await fixture(`拾取中的 ${kind} ${remote}`),c=before.chapters[0],id=kind==='chapter'?before.chapters[1].id:c.sections[1].id;
  const directory=`**/api/v1/books/${before.id}`,text=`**/api/v1/sections/${s.id}/text*`,writePath=kind==='chapter'?`/books/${before.id}/chapter-order`:`/chapters/${c.id}/section-order`;
  let release,seen,finish,first=true,held;const gate=new Promise(r=>release=r),arrived=new Promise(r=>seen=r),drained=new Promise(r=>finish=r);
  const handler=async route=>{if(route.request().method()!=='GET'||!first)return route.continue();first=false;seen();await gate;const response=await route.fetch();assert.equal(response.status(),200);held=await response.json();await route.fulfill({response});finish();};
  try{
   await page.route(directory,handler);await page.route(text,route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成读取失败'}})}));
   await page.getByRole('link',{name:'继续阅读 · '+s.title,exact:true}).click();await bounded(arrived);await page.unroute(text);
   await enter();const handle=page.locator(`[data-reorder-id="${id}"]`);await handle.focus();await page.keyboard.press('Enter');await page.keyboard.press('ArrowUp');
   const draft=structuredClone(grouping(before));if(kind==='chapter')[draft[0],draft[1]]=[draft[1],draft[0]];else [draft[0].items[0],draft[0].items[1]]=[draft[0].items[1],draft[0].items[0]];
   assert.deepEqual(await rendered(),draft);
   if(remote==='permutation'){
    const ids=kind==='chapter'?before.chapters.map(c=>c.id):c.sections.map(s=>s.id);[ids[1],ids[2]]=[ids[2],ids[1]];
    await api(page,'PUT',writePath,kind==='chapter'?{chapter_ids:ids}:{section_ids:ids},{'If-Match':`"${kind==='chapter'?before.version:c.version}"`});
   }else if(kind==='chapter')await api(page,'DELETE',`/chapters/${before.chapters[2].id}`,undefined,{'If-Match':`"${before.version}"`});
   else await api(page,'DELETE',`/sections/${c.sections[2].id}?expected_chapter_id=${c.id}`,undefined,{'If-Match':`"${c.version}"`});
   const latest=await api(page,'GET',`/books/${before.id}`);release();await bounded(drained);await page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
   assert.deepEqual(held,latest);assert.deepEqual(await rendered(),draft);assert.equal(await handle.getAttribute('aria-pressed'),'true');assert.deepEqual(errors,[]);
   const response=page.waitForResponse(r=>r.request().method()==='PUT'&&new URL(r.url()).pathname==='/api/v1'+writePath);
   await page.keyboard.press('Enter');const conflict=await response;assert.equal(conflict.status(),412);assert.equal(conflict.request().headers()['if-match'],`"${kind==='chapter'?before.version:c.version}"`);
   assert.deepEqual(conflict.request().postDataJSON(),kind==='chapter'?{chapter_ids:draft.map(g=>g.id)}:{section_ids:draft[0].items});
   await page.getByText('目录已在别处更新，已刷新为最新顺序。请重新操作一次。',{exact:true}).waitFor();await idle();assert.deepEqual(await rendered(),grouping(latest));
   await page.getByRole('button',{name:'完成',exact:true}).click();await page.getByRole('link',{name:'继续阅读 · '+s.title,exact:true}).waitFor();assert.deepEqual(await rendered(),grouping(latest));assert.deepEqual(errors,[]);
   records.push({kind,remote,before,held,draft,latest,heldGetStatus:200,heldBeforeModeEntry:true,releasedAfterPeerEdit:true,previewRetainedAfterRelease:true,ifMatch:conflict.request().headers()['if-match'],status:conflict.status(),afterDone:await rendered(),errors:[...errors]});
   pass(`held continuation GET loses admission at reorder entry: ${kind} ${remote}, original draft/If-Match, real 412, latest directory after Done`);
  }finally{release();await page.unroute(directory,handler);await page.unroute(text);fs.writeFileSync(path.join(out,'repair-picked-directory.json'),JSON.stringify(records,null,2));}
 }
 // Reload owns loading cleanup even when Escape/Done cancels its epoch. A
 // canceled read must neither publish nor leave the mounted page disabled.
 {
  const {b:before,s}=await fixture('取消重新读取'),chapter=before.chapters[0],directory=`**/api/v1/books/${before.id}`,writePath=`/chapters/${chapter.id}/section-order`,writePattern='**/api/v1'+writePath;
  await enter();const handle=page.locator(`[data-reorder-id="${s.id}"]`);
  await page.route(writePattern,route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成排序失败'}})}));
  await handle.focus();await page.keyboard.press('Enter');await page.keyboard.press('ArrowDown');await page.keyboard.press('Enter');await idle();await page.getByRole('button',{name:'重新加载',exact:true}).waitFor();await page.unroute(writePattern);
  await handle.focus();await page.keyboard.press('Enter');await page.keyboard.press('ArrowDown');
  let release,seen,finish,held,first=true;const gate=new Promise(r=>release=r),arrived=new Promise(r=>seen=r),drained=new Promise(r=>finish=r);
  const handler=async route=>{if(route.request().method()!=='GET'||!first)return route.continue();first=false;const response=await route.fetch();assert.equal(response.status(),200);held=await response.json();seen();await gate;await route.fulfill({response});finish();};
  try{
   await page.route(directory,handler);await page.getByRole('button',{name:'重新加载',exact:true}).click();await bounded(arrived);
   await page.waitForFunction(()=>!document.querySelector('[data-reorder-id][aria-pressed=true]'));await page.keyboard.press('Escape');await page.waitForFunction(()=>!document.querySelector('.book-reorder-bar'));
   const title='取消旧读取后重新验证的新名称';await api(page,'PATCH',`/chapters/${chapter.id}`,{title},{'If-Match':`"${chapter.version}"`});const latest=await api(page,'GET',`/books/${before.id}`);
   release();await bounded(drained);await idle();assert.deepEqual(await rendered(),grouping(before));assert.equal(await page.locator(`#chapter-${chapter.id} h2`).textContent(),chapter.title);assert.equal(await page.locator('[aria-pressed=true][data-reorder-id]').count(),0);
   await page.getByRole('button',{name:'重新加载',exact:true}).click();await page.waitForFunction(({id,title})=>document.querySelector(`#chapter-${id} h2`)?.textContent===title,{id:chapter.id,title});await idle();
   await enter();await handle.focus();await page.keyboard.press('Enter');await page.keyboard.press('ArrowDown');const response=page.waitForResponse(r=>r.request().method()==='PUT'&&new URL(r.url()).pathname==='/api/v1'+writePath);await page.keyboard.press('Enter');const saved=await response;assert.equal(saved.status(),200);assert.equal(saved.request().headers()['if-match'],`"${latest.chapters[0].version}"`);await idle();const final=await api(page,'GET',`/books/${before.id}`);assert.deepEqual(await rendered(),grouping(final));assert.equal(final.chapters[0].title,title);assert.deepEqual(errors,[]);
   fs.writeFileSync(path.join(out,'repair-canceled-reload.json'),JSON.stringify({before,held,latest,followingIfMatch:saved.request().headers()['if-match'],followingStatus:saved.status(),final,errors},null,2));
   pass('reload cancels a picked draft; Escape revokes its held GET without stale publication or stuck loading; explicit revalidation uses latest chapter If-Match');
  }finally{release();await page.unroute(directory,handler);}
 }
 // The opposite ordering is covered by publication-regressions. Here the old
 // preflight response arrives LAST, after a newer scoped-resume publication.
 const {b:before,s}=await fixture('旧删除预检后到'),chapter=before.chapters[0],directory=`**/api/v1/books/${before.id}`,text=`**/api/v1/sections/${s.id}/text*`;
 let releaseResume,releasePreflight,seenResume,seenPreflight,doneResume,donePreflight,gets=0,heldResume,heldPreflight;
 const resumeGate=new Promise(r=>releaseResume=r),preflightGate=new Promise(r=>releasePreflight=r),resumeSeen=new Promise(r=>seenResume=r),preflightSeen=new Promise(r=>seenPreflight=r),resumeDone=new Promise(r=>doneResume=r),preflightDone=new Promise(r=>donePreflight=r);
 const handler=async route=>{
  if(route.request().method()!=='GET')return route.continue();const serial=++gets;
  if(serial===1){seenResume();await resumeGate;const response=await route.fetch();assert.equal(response.status(),200);heldResume=await response.json();await route.fulfill({response});doneResume();}
  else if(serial===2){const response=await route.fetch();assert.equal(response.status(),200);heldPreflight=await response.json();seenPreflight();await preflightGate;await route.fulfill({response});donePreflight();}
  else return route.continue();
 };
 try{
  await page.route(directory,handler);await page.route(text,route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成读取失败'}})}));
  await page.getByRole('link',{name:'继续阅读 · '+s.title,exact:true}).click();await bounded(resumeSeen);await page.unroute(text);
  await page.locator(`#chapter-${chapter.id} .p0-chapter button[aria-haspopup]`).click();await page.getByRole('menuitem',{name:'删除这一章',exact:true}).click();await bounded(preflightSeen);
  const title='保留新版章名，旧预检不得回滚';await api(page,'PATCH',`/chapters/${chapter.id}`,{title},{'If-Match':`"${chapter.version}"`});const latest=await api(page,'GET',`/books/${before.id}`);assert.equal(latest.version,before.version);
  releaseResume();await bounded(resumeDone);await page.waitForFunction(({id,title})=>document.querySelector(`#chapter-${id} h2`)?.textContent===title,{id:chapter.id,title});
  releasePreflight();await bounded(preflightDone);await page.getByText('这一章已更新，请核对名称、节数和音频数量后重新确认。',{exact:true}).last().waitFor();
  assert.ok(gets>=3);assert.equal(await page.getByRole('dialog').getByRole('button',{name:'永久删除',exact:true}).isDisabled(),true);assert.equal(await page.locator(`#chapter-${chapter.id} h2`).textContent(),title);assert.deepEqual(heldResume,latest);assert.deepEqual(heldPreflight,before);
  await page.getByRole('dialog').getByRole('button',{name:'取消',exact:true}).click();
  const response=page.waitForResponse(r=>r.request().method()==='PUT'&&new URL(r.url()).pathname===`/api/v1/chapters/${chapter.id}/section-order`);
  await page.locator(`.p0-srow[data-drop-id="${s.id}"] button[aria-haspopup]`).click();await page.getByRole('menuitem',{name:'下移',exact:true}).click();const saved=await response;
  assert.equal(saved.status(),200);assert.equal(saved.request().headers()['if-match'],`"${latest.chapters[0].version}"`);await idle();const final=await api(page,'GET',`/books/${before.id}`);assert.deepEqual(await rendered(),grouping(final));assert.equal(final.chapters[0].title,title);assert.deepEqual(final.chapters[0].sections.map(s=>s.id),[chapter.sections[1].id,s.id,chapter.sections[2].id]);assert.deepEqual(errors,[]);
  fs.writeFileSync(path.join(out,'repair-preflight-last.json'),JSON.stringify({before,heldPreflight,heldResume,latest,gets,followingIfMatch:saved.request().headers()['if-match'],followingStatus:saved.status(),final,errors},null,2));
  pass('older real deletion preflight revalidates after newer resume publication at equal Book.version; latest title and following chapter If-Match/order survive');
 }finally{releaseResume();releasePreflight();await page.unroute(directory,handler);await page.unroute(text);page.off('pageerror',onError);}
};
