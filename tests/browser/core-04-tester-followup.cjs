const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
module.exports=async({page,api,origin,width,evidence})=>{
 const records=[];
 for(const theme of ['dark','light']){
  await page.emulateMedia({colorScheme:theme});
  let book=await api(page,'POST','/books',{title:`恢复已移除节 ${width} ${theme}`});
  book=await api(page,'POST',`/books/${book.id}/chapters`,{title:'合成章'},{'If-Match':`"${book.version}"`});
  const chapter=book.chapters[0];let section=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'合成历史节',text:'第一版正文'},{'If-Match':`"${chapter.version}"`});
  const historical=section.current_revision.id;
  section=await api(page,'POST',`/sections/${section.id}/revisions`,{base_revision_id:historical,text:'第二版正文'});
  await page.goto(`${origin}/books/${book.id}/chapters/${chapter.id}/sections/${section.id}?revision=${historical}`);
  await page.locator('#historical-revision').waitFor();
  await page.getByRole('button',{name:'恢复为此版本',exact:true}).click();
  const dialog=page.getByRole('dialog',{name:'用第 1 版的内容写成第 3 版',exact:true});await dialog.waitFor();
  book=await api(page,'GET',`/books/${book.id}`);const current=book.chapters.find(c=>c.id===chapter.id);
  await api(page,'DELETE',`/sections/${section.id}?expected_chapter_id=${chapter.id}`,undefined,{'If-Match':`"${current.version}"`});
  const wire=[],requests=[],errors=evidence.errors.length;
  const response=r=>{if(r.request().method()==='POST'&&r.url().endsWith(`/sections/${section.id}/revisions/${historical}/restore`))wire.push({status:r.status(),method:r.request().method(),base:r.request().postDataJSON().base_revision_id});};page.on('response',response);const request=r=>{if(r.method()==='POST'&&r.url().endsWith(`/sections/${section.id}/revisions/${historical}/restore`))requests.push(r.url());};page.on('request',request);
  await dialog.getByRole('button',{name:'写成第 3 版',exact:true}).focus();await page.keyboard.press('Enter');
  await page.locator('#main .not-found').getByRole('heading',{name:'找不到这个页面',exact:true}).waitFor();
  await page.waitForFunction(()=>document.activeElement===document.getElementById('main'));
  assert.deepEqual(wire,[{status:404,method:'POST',base:section.current_revision.id}]);
  assert.equal(await page.locator('dialog[open],.section-header,.p0-body,#historical-revision').count(),0);
  assert.equal(await page.locator('#main').evaluate(n=>n.matches(':focus-visible')&&getComputedStyle(n).outlineStyle!=='none'),true);
  await page.keyboard.press('Enter');assert.equal(wire.length,1);assert.equal(requests.length,1);
  await page.evaluate(()=>document.fonts.ready);
  await page.screenshot({path:path.join(process.env.EVIDENCE_DIR,`deleted-restore-404-${width}-${theme}.png`),fullPage:true});
  await page.keyboard.press('Tab');assert.equal(await page.getByRole('link',{name:'返回我的书库',exact:true}).evaluate(n=>n===document.activeElement&&n.matches(':focus-visible')),true);
  await page.keyboard.press('Enter');await page.waitForURL(origin+'/library');await page.locator('.library-toolbar').waitFor();assert.equal(wire.length,1);assert.equal(requests.length,1);page.off('response',response);page.off('request',request);
  const expected=evidence.errors.splice(errors);assert.ok(expected.every(e=>/Failed to load resource.*404/.test(e)),JSON.stringify(expected));evidence.expectedHttp.push(...expected);
  records.push({width,theme,wire,restoreRequests:requests.length,canonical404:true,staleReaderRemoved:true,mainKeyboardFocus:true,returnLinkKeyboardFocus:true,noRetry:true});
  book=await api(page,'GET',`/books/${book.id}`);await api(page,'DELETE',`/books/${book.id}`,undefined,{'If-Match':`"${book.version}"`});const trash=(await api(page,'GET','/trash/books?limit=100')).items.find(t=>t.id===book.id);await api(page,'DELETE',`/trash/books/${book.id}`,undefined,{'If-Match':`"${trash.version}"`});
 }
 fs.writeFileSync(path.join(process.env.EVIDENCE_DIR,`tester-followup-${width}.json`),JSON.stringify(records,null,2));
};
