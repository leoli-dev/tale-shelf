const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
module.exports=async function({page,api,bookId,sectionId,chapterId,label,origin,out,pass}){
 const records=[],directoryPattern=`**/api/v1/books/${bookId}`,textPattern=`**/api/v1/sections/${sectionId}/text*`;
 const bounded=p=>Promise.race([p,new Promise((_,reject)=>{const timer=setTimeout(()=>reject(Error('Held publication response timed out')),20000);timer.unref();})]);
 for(const serverFirst of [false,true])for(const kind of ['chapter','section']){
  await page.goto(origin+'/books/'+bookId);await page.getByRole('link',{name:label,exact:true}).waitFor();
  let releaseGet,seenGet,drainGet,releaseWrite,seenWrite,drainWrite,first=true,heldGet,heldWrite;
  const getGate=new Promise(r=>releaseGet=r),getSeen=new Promise(r=>seenGet=r),getDone=new Promise(r=>drainGet=r),writeGate=new Promise(r=>releaseWrite=r),writeSeen=new Promise(r=>seenWrite=r),writeDone=new Promise(r=>drainWrite=r);
  const before=await api(page,'GET',`/books/${bookId}`),movingChapter=before.chapters[0],target=before.chapters.find(c=>c.id===chapterId),movingSection=target.sections[0];
  const writePath=kind==='chapter'?`/books/${bookId}/chapter-order`:`/chapters/${chapterId}/section-order`,writePattern='**/api/v1'+writePath;
  const getHandler=async route=>{if(route.request().method()!=='GET'||!first)return route.continue();first=false;let response;if(serverFirst){response=await route.fetch();heldGet=await response.json();}seenGet();await getGate;if(!response){response=await route.fetch();heldGet=await response.json();}await route.fulfill({response});drainGet();};
  const writeHandler=async route=>{const response=await route.fetch();assert.equal(response.status(),200);heldWrite=await response.json();seenWrite();await writeGate;await route.fulfill({response});drainWrite();};
  try{
   await page.route(directoryPattern,getHandler);await page.route(writePattern,writeHandler);
   await page.route(textPattern,route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成读取失败'}})}));
   await page.getByRole('link',{name:label,exact:true}).click();await bounded(getSeen);await page.unroute(textPattern);
   const menu=kind==='chapter'?page.locator(`#chapter-${movingChapter.id} .p0-chapter button[aria-haspopup]`):page.locator(`.p0-srow[data-drop-id="${movingSection.id}"] button[aria-haspopup]`);
   await menu.click();await page.getByRole('menuitem',{name:'下移',exact:true}).click();await bounded(writeSeen);
   // APIRequestContext shares this client's cookies but is a separate client:
   // these real later server edits bypass the held page response routes.
   const remoteTitle=kind==='chapter'?`后到目录 ${kind} ${serverFirst}`:heldWrite.title,remoteChapter=`独立章版本 ${kind} ${serverFirst}`;
   await api(page,'PATCH',`/chapters/${chapterId}`,{title:remoteChapter},{'If-Match':`"${heldWrite.chapters.find(c=>c.id===chapterId).version}"`});
   const chapterEdited=await api(page,'GET',`/books/${bookId}`);assert.equal(chapterEdited.version,heldWrite.version);
   if(kind==='chapter')await api(page,'PATCH',`/books/${bookId}`,{title:remoteTitle},{'If-Match':`"${chapterEdited.version}"`});const latest=await api(page,'GET',`/books/${bookId}`);
   if(serverFirst){releaseWrite();await bounded(writeDone);await page.waitForFunction(()=>!document.querySelector('.p0-actions button:disabled'));releaseGet();await bounded(getDone);}
   else{releaseGet();await bounded(getDone);releaseWrite();await bounded(writeDone);}
   await page.waitForFunction(({title,chapter})=>document.querySelector('.p0-bookhero h1')?.textContent===title&&[...document.querySelectorAll('.p0-chapter')].some(n=>n.textContent.includes(chapter)),{title:remoteTitle,chapter:remoteChapter});
   assert.deepEqual(await page.locator('[data-chapter-block]').evaluateAll(ns=>ns.map(n=>({id:n.dataset.dropId,items:[...n.querySelectorAll('.p0-srow')].map(s=>s.dataset.dropId)}))),latest.chapters.map(c=>({id:c.id,items:c.sections.map(s=>s.id)})));
   // Following chapter-scoped write must also retain the independent version.
   const currentTarget=latest.chapters.find(c=>c.id===chapterId),nextSection=currentTarget.sections[0];
   const nextRequest=page.waitForRequest(r=>r.method()==='PUT'&&new URL(r.url()).pathname===`/api/v1/chapters/${chapterId}/section-order`);
   await page.unroute(writePattern,writeHandler);await page.locator(`.p0-srow[data-drop-id="${nextSection.id}"] button[aria-haspopup]`).click();await page.getByRole('menuitem',{name:'下移',exact:true}).click();const sectionRequest=await nextRequest;
   assert.equal(sectionRequest.headers()['if-match'],`"${currentTarget.version}"`);await page.waitForFunction(()=>!document.querySelector('.p0-actions button:disabled'));
   const following=await api(page,'GET',`/books/${bookId}`),nextPatch=page.waitForRequest(r=>r.method()==='PATCH'&&new URL(r.url()).pathname===`/api/v1/books/${bookId}`);
   await page.getByRole('button',{name:'书的操作',exact:true}).click();await page.getByRole('menuitem',{name:'编辑书名和作者',exact:true}).click();await page.getByRole('dialog').locator('input[name=title]').fill(remoteTitle+' 已验证');await page.getByRole('dialog').getByRole('button',{name:'保存',exact:true}).click();const patch=await nextPatch;assert.equal(patch.headers()['if-match'],`"${following.version}"`);await page.waitForFunction(()=>!document.querySelector('dialog[open]'));
   const final=await api(page,'GET',`/books/${bookId}`);assert.equal(final.title,remoteTitle+' 已验证');assert.equal(await page.locator('.p0-bookhero h1').textContent(),final.title);assert.equal(await page.getByText('目录已在别处更新，已刷新为最新顺序。请重新操作一次。',{exact:true}).count(),0);
   records.push({serverFirst,kind,heldGet,heldWrite,latest,followingSectionIfMatch:sectionRequest.headers()['if-match'],followingBookIfMatch:patch.headers()['if-match'],final});
   pass(`held ${kind} write and ${serverFirst?'server-earlier late GET':'server-later GET before write response'} retain exact title/order and following book/chapter If-Match`);
  }finally{releaseGet();releaseWrite();await page.unroute(directoryPattern,getHandler);await page.unroute(writePattern,writeHandler);await page.unroute(textPattern);fs.writeFileSync(path.join(out,'repair-publication-both-directions.json'),JSON.stringify(records,null,2));}
 }
 // Deletion preflight also publishes a directory, without entering run's lock.
 // Preserve its fresh snapshot when a previously requested reconciliation arrives.
 await page.goto(origin+'/books/'+bookId);await page.getByRole('link',{name:label,exact:true}).waitFor();
 let release,seen,finished,held,gets=0;const gate=new Promise(r=>release=r),arrived=new Promise(r=>seen=r),drained=new Promise(r=>finished=r);
 const handler=async route=>{if(route.request().method()!=='GET')return route.continue();gets++;if(gets!==1)return route.continue();const response=await route.fetch();held=await response.json();seen();await gate;await route.fulfill({response});finished();};
 try{
  await page.route(directoryPattern,handler);await page.route(textPattern,route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成读取失败'}})}));
  await page.getByRole('link',{name:label,exact:true}).click();await bounded(arrived);await page.unroute(textPattern);
  const title='删除预检发布的新章名',oldChapter=held.chapters.find(c=>c.id===chapterId);await api(page,'PATCH',`/chapters/${chapterId}`,{title},{'If-Match':`"${oldChapter.version}"`});const latest=await api(page,'GET',`/books/${bookId}`);assert.equal(latest.version,held.version);
  await page.locator(`#chapter-${chapterId} .p0-chapter button[aria-haspopup]`).click();await page.getByRole('menuitem',{name:'删除这一章',exact:true}).click();await page.getByText('这一章已更新，请核对名称、节数和音频数量后重新确认。',{exact:true}).last().waitFor();await page.getByRole('dialog').getByRole('button',{name:'取消',exact:true}).click();
  const verified=page.waitForResponse(r=>r.request().method()==='GET'&&new URL(r.url()).pathname===`/api/v1/books/${bookId}`&&r.status()===200&&gets>=3);release();await bounded(drained);await verified;await page.waitForFunction(()=>!document.querySelector('dialog[open]'));
  await page.waitForFunction(({chapterId,title})=>document.querySelector(`#chapter-${chapterId} h2`)?.textContent===title,{chapterId,title});
  const target=latest.chapters.find(c=>c.id===chapterId),section=target.sections[0],request=page.waitForRequest(r=>r.method()==='PUT'&&new URL(r.url()).pathname===`/api/v1/chapters/${chapterId}/section-order`);
  await page.locator(`.p0-srow[data-drop-id="${section.id}"] button[aria-haspopup]`).click();await page.getByRole('menuitem',{name:'下移',exact:true}).click();const following=await request;assert.equal(following.headers()['if-match'],`"${target.version}"`);await page.waitForFunction(()=>!document.querySelector('.p0-actions button:disabled'));assert.ok(gets>=3);
  fs.writeFileSync(path.join(out,'repair-other-publisher.json'),JSON.stringify({held,latest,gets,followingIfMatch:following.headers()['if-match'],title:await page.locator(`#chapter-${chapterId} h2`).textContent()},null,2));pass('late reconciliation cannot replace deletion-preflight publication with equal Book.version; following chapter If-Match stays current');
 }finally{release();await page.unroute(directoryPattern,handler);await page.unroute(textPattern);}
 await require('./ux-03-directory-lifecycle.cjs')({page,api,origin,out,pass});
};
