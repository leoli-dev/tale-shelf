const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
async function longChapterCase({page,api,put,playing,bookId,chapterId,sectionId,renditionId}){
 const out=process.env.EVIDENCE_DIR,records=[],longChapter='第一章　'+'合成章名'.repeat(20),fixtures=[['F1','第一章','合成起点'],['F2','第一章','一、'+'合成节名'.repeat(12)],['F3',longChapter,'合成起点'],['F4',longChapter,'A'.repeat(200)]];
 const save=()=>fs.writeFileSync(path.join(out,'long-chapter-results.json'),JSON.stringify({source_sha:process.env.SOURCE_SHA,layout:'UX-03 single section-title action with full chapter/section explanation',records},null,2));
 for(const [fixture,chapterTitle,sectionTitle]of fixtures){
  const directory=await api(page,'GET',`/books/${bookId}`),chapter=directory.chapters.find(c=>c.id===chapterId),section=await api(page,'GET',`/sections/${sectionId}`);
  await api(page,'PATCH',`/chapters/${chapterId}`,{title:chapterTitle},{'If-Match':`"${chapter.version}"`});await api(page,'PATCH',`/sections/${sectionId}`,{title:sectionTitle},{'If-Match':`"${section.version}"`});
  for(const width of [320,390,768,1440])for(const theme of ['dark','light']){
   await put(0,96000);await page.setViewportSize({width,height:width<768?844:900});await page.emulateMedia({colorScheme:theme});await page.goto(`https://gateway/books/${bookId}`);await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);
   const label=`继续收听 · ${sectionTitle}`,button=page.getByRole('button',{name:label,exact:true});await button.waitFor();assert.equal((await button.textContent()).trim(),label);assert.equal(await button.getAttribute('aria-label'),label);
   const geometry=await button.evaluate(n=>{
    const rect=e=>{const r=e.getBoundingClientRect();return{x:r.x,y:r.y,right:r.right,bottom:r.bottom,width:r.width,height:r.height};};
    return{viewport:innerWidth,documentWidth:document.documentElement.scrollWidth,button:rect(n),actions:rect(n.closest('.p0-actions')),parts:[...n.children].map(e=>({box:rect(e),client:e.clientWidth,scroll:e.scrollWidth})),explanation:rect(document.querySelector('.book-resume-explanation'))};
   });
   const record={fixture,width,theme,accessibleName:label,geometry};records.push(record);await button.screenshot({path:path.join(out,`book-slots-${fixture}-${width}-${theme}.png`)});save();
   const g=geometry;assert.equal(g.documentWidth,width);assert.ok(g.button.right<=g.actions.right+.5);assert.ok(g.button.height>=44);
   for(const part of g.parts)assert.ok(part.box.x>=g.button.x&&part.box.right<=g.button.right+.5,JSON.stringify(record));
   assert.ok(g.explanation.right<=width);const explanation=await page.locator('.book-resume-explanation').textContent();assert.ok(explanation.includes(chapterTitle)&&explanation.includes(sectionTitle));
   const f1=records.find(r=>r.fixture==='F1'&&r.width===width&&r.theme===theme);assert.equal(g.button.height,f1.geometry.button.height);
   if(fixture==='F4'&&width<768)assert.ok(g.parts[1].scroll>g.parts[1].client);
   await button.click();await playing(page);assert.equal(await page.locator('audio:not([data-preview-audio])').getAttribute('data-rendition'),renditionId);record.startedRendition=renditionId;record.startedPosition=await page.locator('audio:not([data-preview-audio])').evaluate(a=>a.currentTime);assert.ok(Math.abs(record.startedPosition-93)<=1);await page.locator('.p0-player').getByRole('button',{name:'暂停',exact:true}).click();
  }
 }
 save();await page.setViewportSize({width:1440,height:900});await page.emulateMedia({colorScheme:'dark'});
}
module.exports={longChapterCase};
