const assert=require('node:assert/strict');
const fs=require('node:fs'),path=require('node:path');
const {api,origin,out}=require('./tts-09-support.cjs');
const {traceBookmarkDispatch,holdBookmarkRead}=require('./ux-04-held-requests.cjs');
const frame=page=>page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
async function historyRevisionProof(page,log){
 await traceBookmarkDispatch(page);
 let b=await api(page,'POST','/books',{title:'历史焦点合成测试'});
 b=await api(page,'POST',`/books/${b.id}/chapters`,{title:'一'},{'If-Match':`"${b.version}"`});const c=b.chapters[0];
 const text=Array.from({length:45},(_,i)=>`第 ${i+1} 段合成正文。风从海边吹来，她把信收好，沿着石阶往灯塔走去。`).join('\n');
 let s=await api(page,'POST',`/chapters/${c.id}/sections`,{title:'历史焦点',text},{'If-Match':`"${c.version}"`});
 const old=await api(page,'POST','/bookmarks',{section_id:s.id,revision_id:s.current_revision.id,char_offset:500});
 s=await api(page,'POST',`/sections/${s.id}/revisions`,{base_revision_id:s.current_revision.id,text:text+'\n当前版本。'});
 const url=`${origin}/books/${b.id}/chapters/${c.id}/sections/${s.id}`,source=`section-bookmark-desktop-${old.id}`;
 // Count across reader remounts, including any erroneous POP jump.
 await page.evaluate(()=>{window.__revisionJumps=[];document.addEventListener('taleshelf:bookmark-jump',e=>window.__revisionJumps.push({revision:document.querySelector('.section-main')?.dataset.readerRevision,offset:e.detail}),true);});
 for(const mode of ['late','early','tab','expired','unavailable','superseded','removed']){
  await page.goto(url);await page.locator('.p0-body').waitFor();await page.getByRole('radio',{name:/^书签 /}).check();
  await page.locator(`#${source}`).waitFor();await page.emulateMedia({reducedMotion:'reduce'});
  await page.evaluate(()=>{window.__revisionJumps=[];document.addEventListener('taleshelf:bookmark-jump',e=>window.__revisionJumps.push({revision:document.querySelector('.section-main')?.dataset.readerRevision,offset:e.detail}),true);});
  await page.locator('.section-main').hover();await page.mouse.wheel(0,520);await page.waitForFunction(()=>document.querySelector('.section-main').scrollTop>300);await page.waitForTimeout(120);
  await page.locator(`#${source}`).focus();const manual=await page.locator('.section-main').evaluate(n=>n.scrollTop);
  await page.keyboard.press('Enter');await page.locator('#bookmark-revision').waitFor();await page.getByText('1 个书签',{exact:true}).waitFor();await frame(page);
  assert.equal(await page.locator('#main').evaluate(n=>n===document.activeElement),true);
  await page.locator('.section-main').evaluate(n=>n.scrollTop=310);const banner=await page.locator('.section-main').evaluate(n=>n.scrollTop);
  if(mode==='unavailable'){await page.getByRole('radio',{name:'音频',exact:true}).check();await page.locator('#main').focus();}
  if(mode==='removed')await api(page,'DELETE',`/bookmarks/${old.id}`);
  const read=await holdBookmarkRead(page,{section:s.id,pathname:new URL(url).pathname,revision:s.current_revision.id});
  try{
   await page.evaluate(({early,revision})=>{
    const original=requestAnimationFrame;window.__restoreRAF=original;window.__restorePhase=[];
    window.requestAnimationFrame=callback=>{
     const record=()=>{const main=document.querySelector('.section-main');window.__restorePhase.push({revision:main?.dataset.readerRevision,selector:main?.dataset.readerSelector,callback:String(callback)});};
     if(early){record();callback(performance.now());return 0;}
     const deadline=performance.now()+5000;
     const ready=time=>{const main=document.querySelector('.section-main');if(main?.dataset.readerRevision===revision&&main.dataset.readerSelector===''||performance.now()>deadline){record();callback(time);}else original(ready);};
     return original(ready);
    };
   },{early:mode==='early',revision:s.current_revision.id});
   await page.goBack();
   await page.evaluate(()=>{window.requestAnimationFrame=window.__restoreRAF;});
   await read.wait();await page.getByText('第 2 版正文',{exact:true}).waitFor();await frame(page);
   await page.waitForTimeout(180);
   const phase=await page.evaluate(()=>window.__restorePhase);assert.ok(phase.some(frame=>frame.revision===(mode==='early'?old.revision_id:s.current_revision.id)));
   const pendingFocus=await page.evaluate(()=>document.activeElement.id);assert.equal(pendingFocus,'main','Held destination list keeps a visible reader fallback');
   assert.ok(Math.abs(await page.locator('.section-main').evaluate(n=>n.scrollTop)-manual)<1);let settledScroll=manual;
   let selected;if(mode==='expired')await page.waitForTimeout(3200);
   if(mode==='tab'){await page.keyboard.press('Tab');selected=await page.evaluate(()=>({tag:document.activeElement.tagName,text:document.activeElement.textContent,id:document.activeElement.id}));settledScroll=await page.locator('.section-main').evaluate(n=>n.scrollTop);}

   if(mode==='superseded'){await page.getByRole('link',{name:'查看全部书签 ›',exact:true}).click();await page.getByRole('heading',{name:'书签',exact:true}).waitFor();}
   await read.release();
   if(mode==='superseded'){await frame(page);assert.equal(new URL(page.url()).pathname,'/bookmarks');assert.equal(await page.locator('#main').evaluate(n=>n===document.activeElement),true);log(`cross-revision-pop-${mode}`,{manual});continue;}
   await page.waitForFunction(()=>!document.querySelector('.section-reader-side [data-bookmarks-pending="true"]'));await frame(page);fs.writeFileSync(path.join(out,`cross-revision-${mode}-release.json`),JSON.stringify({pendingFocus,after:await page.evaluate(()=>({focus:document.activeElement.id,main:document.querySelector('.section-main')?.scrollTop})),held:read.record},null,2));
   if(mode==='tab')assert.deepEqual(await page.evaluate(()=>({tag:document.activeElement.tagName,text:document.activeElement.textContent,id:document.activeElement.id})),selected);
   else if(mode==='unavailable')assert.equal(await page.locator('#main').evaluate(n=>n===document.activeElement),true);
   else if(mode==='removed'||mode==='expired')assert.equal(await page.locator('#main').evaluate(n=>n===document.activeElement),true);
   else {await frame(page);await page.waitForTimeout(160);assert.equal(await page.evaluate(id=>document.activeElement.id===id,source),true,'Released bookmark GET must restore the exact originating row');}
   assert.ok(Math.abs(await page.locator('.section-main').evaluate(n=>n.scrollTop)-settledScroll)<1);
   assert.deepEqual(await page.evaluate(()=>window.__revisionJumps),[]);
   await page.goForward();await page.locator('#bookmark-revision').waitFor();await page.waitForFunction(y=>Math.abs(document.querySelector('.section-main').scrollTop-y)<1,banner,{timeout:5000});await frame(page);
   assert.equal(await page.locator('#main').evaluate(n=>n===document.activeElement),true);assert.deepEqual(await page.evaluate(()=>window.__revisionJumps),[]);
   const details={manual,banner,source,pendingFocus,phase,held:read.record,focusAfterRelease:mode,zeroPopJumps:true};fs.writeFileSync(path.join(out,`cross-revision-${mode}.json`),JSON.stringify(details,null,2));log(`cross-revision-pop-${mode}`,details);
  }finally{await read.stop();}
 }
}
module.exports={historyRevisionProof};
