const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core'),{executablePath}=require('./design-compare.cjs');
const {api,login,origin,out,until}=require('./tts-09-support.cjs');
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage','--autoplay-policy=no-user-gesture-required']});
 const context=await browser.newContext({viewport:{width:1440,height:900},deviceScaleFactor:2,ignoreHTTPSErrors:true}),page=await context.newPage(),peer=await context.newPage(),checks=[],requests=[],errors=[];
 const pass=name=>{checks.push(name);console.log('PASS',name);fs.writeFileSync(path.join(out,'review-checks.json'),JSON.stringify(checks,null,2));};
 page.on('request',r=>requests.push({path:new URL(r.url()).pathname,query:new URL(r.url()).search,method:r.method()}));page.on('pageerror',e=>errors.push(e.message));
 try{
  assert.equal(browser.version(),'138.0.7204.303');await login(page);await page.locator('.library-toolbar').waitFor();await peer.goto(origin+'/queue');
  let b=await api(peer,'POST','/books',{title:'续读验收',author:'合成作者'});
  for(const title of ['原章','当前章'])b=await api(peer,'POST',`/books/${b.id}/chapters`,{title},{'If-Match':`"${b.version}"`});
  let first=await api(peer,'POST',`/chapters/${b.chapters[0].id}/sections`,{title:'保存的节',text:'保存的正文。'.repeat(100)},{'If-Match':`"${b.chapters[0].version}"`});
  const saved=first.current_revision.id,offset=5;
  await api(peer,'PUT',`/books/${b.id}/reading-progress`,{section_id:first.id,revision_id:saved,char_offset:offset,client_ts_ms:Date.now()});
  await page.goto(origin+'/library');const read=page.locator('.resume-card a');await read.waitFor();assert.ok((await read.getAttribute('href')).includes(b.chapters[0].id));
  const newTabPromise=context.waitForEvent('page');await read.click({button:'middle'});const newTab=await newTabPromise;await newTab.locator('.p0-body').waitFor();assert.ok(newTab.url().includes(`/sections/${first.id}?revision=${saved}&offset=${offset}`));await newTab.close();pass('reading resume remains a native middle-click link while ordinary activation validates its displayed intent');
  const beforeMove=await api(peer,'GET',`/books/${b.id}`),target=beforeMove.chapters[1];
  await api(peer,'POST',`/sections/${first.id}/move?expected_chapter_id=${b.chapters[0].id}`,{target_chapter_id:target.id,target_chapter_version:target.version},{'If-Match':`"${beforeMove.chapters[0].version}"`});
  await api(peer,'POST',`/sections/${first.id}/revisions`,{base_revision_id:saved,text:'较新的正文，旧版仍然可读。'});
  await read.focus();await page.keyboard.press('Enter');await page.locator('.p0-body').waitFor();
  assert.ok(page.url().includes(`/chapters/${target.id}/sections/${first.id}?revision=${saved}&offset=${offset}`),page.url());pass('mounted reading entry uses canonical moved chapter while retaining saved revision/offset on Enter');
  await page.goto('about:blank');await page.waitForTimeout(300);
  await api(peer,'PUT',`/books/${b.id}/reading-progress`,{section_id:first.id,revision_id:saved,char_offset:offset,client_ts_ms:Date.now()+1000});
  await page.goto(origin+'/library');await page.locator('.resume-card a').waitFor();first=await api(peer,'GET',`/sections/${first.id}`);
  const beforeDelete=await api(peer,'GET',`/books/${b.id}`);
  await api(peer,'DELETE',`/sections/${first.id}?expected_chapter_id=${target.id}`,undefined,{'If-Match':`"${beforeDelete.chapters[1].version}"`});
  await page.locator('.resume-card a').click();const recovery=page.getByRole('status').filter({hasText:'阅读位置已更新，请重新选择。'});await recovery.waitFor();await recovery.getByRole('button',{name:'重新读取',exact:true}).waitFor();assert.equal(new URL(page.url()).pathname,'/library');assert.equal(await page.locator('.not-found').count(),0);pass('deleted displayed reading target refreshes in place with useful recovery instead of a broken route');
  b=await api(peer,'GET',`/books/${b.id}`);
  const s=await api(peer,'POST',`/chapters/${target.id}/sections`,{title:'原生文件验收',text:'海边的灯亮了。'.repeat(120)},{'If-Match':`"${b.chapters[1].version}"`});
  const provider=await api(peer,'POST','/admin/tts/providers',{kind:'minimax',label:'合成来源',base_url:'http://mock-tts:8101',secret:'mock-key'}),model=(await api(peer,'GET',`/admin/tts/providers/${provider.id}/models`)).items[0];await api(peer,'PATCH',`/admin/tts/models/${model.id}`,{enabled:true});
  async function generate(speed){const job=await api(peer,'POST',`/sections/${s.id}/generate`,{model_id:model.id,voice_key:model.default_voice_key,options:{...model.default_options,speed}},{'Idempotency-Key':`review-${speed}`});const done=await until(peer,()=>api(peer,'GET',`/jobs/${job.id}`),j=>{assert.notEqual(j.status,'failed',JSON.stringify(j));return j.status==='completed';});return (await api(peer,'GET',`/sections/${s.id}/audio`)).items.find(r=>r.id===done.result_rendition_id);}
  const old=await generate(1),current=await generate(1.1);
  await page.goto('about:blank');await page.waitForTimeout(300);await api(peer,'PUT','/playback/progress',{rendition_id:old.id,position_ms:12000,duration_ms:old.duration_ms,completed:false,client_ts_ms:Date.now()+1000});
  await page.goto(origin+'/library');await page.locator('.resume-card button').waitFor();const before=requests.filter(r=>r.path==='/api/v1/me/resume').length;
  let release,arrive;const held=new Promise(r=>release=r),arrived=new Promise(r=>arrive=r),file=`**/api/v1/audio/${old.id}/file`;
  await page.route(file,async route=>{arrive();await held;await route.continue();});
  try{
   await page.locator('.resume-card button').click();await arrived;await page.waitForFunction(()=>document.querySelector('audio:not([data-preview-audio])')?.readyState===0);
   await api(peer,'DELETE',`/audio/${old.id}`);const native404=page.waitForResponse(r=>r.url().includes(`/audio/${old.id}/file`)&&r.status()===404);release();await native404;
   await page.locator('.p0-player [role=status]').filter({hasText:'音频暂时无法播放，请重试。'}).waitFor();await page.waitForFunction(()=>!document.querySelector('.resume-card'));
   await page.waitForTimeout(200);assert.equal(requests.filter(r=>r.path==='/api/v1/me/resume').length,before+1);assert.equal(requests.filter(r=>r.path===`/api/v1/audio/${current.id}/file`).length,0);
   assert.equal(await page.locator('audio:not([data-preview-audio])').evaluate(a=>a.paused),true);
   await page.locator('.p0-player').getByRole('button',{name:'重试',exact:true}).click();await page.locator('.p0-player [role=status]').filter({hasText:'这个声音版本已被删除，请重新选择。'}).waitFor();assert.equal(requests.filter(r=>r.path==='/api/v1/me/resume').length,before+1);
  }finally{release();await page.unroute(file);}
  pass('held native file deleted after start returns refreshes only its matching card once, preserves errors/retry and never substitutes current audio');
  await api(peer,'PUT','/playback/progress',{rendition_id:current.id,position_ms:12000,duration_ms:current.duration_ms,completed:false,client_ts_ms:Date.now()+2000});
  await page.getByRole('link',{name:'生成队列',exact:true}).first().click();await page.locator('.queue-page').waitFor();
  const unrelatedBefore=requests.filter(r=>r.path==='/api/v1/me/resume').length;
  await page.getByRole('link',{name:'书库',exact:true}).first().click();await page.locator('.resume-card button').waitFor();
  await page.locator('.p0-player').getByRole('button',{name:'重试',exact:true}).click();await page.locator('.p0-player [role=status]').filter({hasText:'这个声音版本已被删除，请重新选择。'}).waitFor();await page.waitForTimeout(150);
  assert.equal(requests.filter(r=>r.path==='/api/v1/me/resume').length,unrelatedBefore+1);assert.equal(await page.locator('.resume-card button').count(),1);pass('an unrelated retained player retry does not refresh the newly displayed listening card');
  const resumesBeforeSearch=requests.filter(r=>r.path==='/api/v1/me/resume').length;
  const books=[];for(let n=0;n<31;n++)books.push(await api(peer,'POST','/books',{title:`游标-${String(n).padStart(2,'0')}`}));
  await page.getByRole('radio',{name:'书名',exact:true}).check();await page.getByRole('searchbox').fill('游标-');await page.waitForFunction(()=>document.querySelectorAll('.library-grid li').length===30);assert.equal(await page.locator('.library-list-heading>span').innerText(),'31 本');
  await api(peer,'PATCH',`/books/${books[0].id}`,{title:'游标-99'},{'If-Match':'"1"'});
  await page.getByRole('button',{name:'加载更多',exact:true}).click();await page.waitForFunction(()=>document.querySelectorAll('.library-grid li').length===31);
  const links=await page.locator('.library-grid a').evaluateAll(nodes=>nodes.map(n=>n.getAttribute('href')));assert.equal(new Set(links).size,31);assert.equal(await page.locator('.library-list-heading>span').innerText(),'31 本');pass('30+1 matching total stays 31 and a title crossing the cursor never renders a duplicate identity');
  await page.getByRole('searchbox').fill('游标');await page.waitForFunction(()=>document.querySelectorAll('.library-grid li').length===30);await page.getByRole('button',{name:'加载更多',exact:true}).waitFor();
  const fail='**/api/v1/books?**';await page.route(fail,route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成失败'}})}));
  await page.getByRole('searchbox').fill('替换失败');await page.getByText('搜索未完成，请重新加载。',{exact:true}).waitFor();assert.equal(await page.locator('.library-grid').count(),0);assert.equal(await page.getByRole('button',{name:'加载更多',exact:true}).count(),0);assert.equal(await page.locator('.library-list-heading>span').count(),0);await page.unroute(fail);
  await page.getByRole('button',{name:'重新加载',exact:true}).click();await page.getByRole('heading',{name:'没有找到符合条件的书籍',exact:true}).waitFor();assert.equal(requests.filter(r=>r.path==='/api/v1/me/resume').length,resumesBeforeSearch);pass('failed replacement search hides old identities, labels and pagination; retry uses the new search without refetching resume');
  const covers=[],captureFailures=[];
  for(const width of [390,1440])for(const theme of ['dark','light']){
   await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.goto(origin+`/books/${b.id}`);await page.locator('.p0-bookhero .book-cover-shelf').waitFor();await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);
   const bookCover=await page.locator('.p0-bookhero .book-cover-shelf').boundingBox();assert.equal(bookCover.width,width===390?84:112);assert.equal(bookCover.height,width===390?135:180);
   await page.goto(origin+'/queue');await page.locator('.p0-job .book-cover-shelf').first().waitFor();await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);
   const queueCover=await page.locator('.p0-job .book-cover-shelf').first().boundingBox();assert.equal(queueCover.width,34);assert.equal(queueCover.height,54);assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));covers.push({width,theme,bookCover,queueCover});
   fs.writeFileSync(path.join(out,'review-cover-geometry.json'),JSON.stringify({source_sha:process.env.SOURCE_SHA,covers},null,2));
  }
  pass('shared shelf cover preserves established book and existing queue-cover dimensions in both themes and widths');
  // Supplemental captures follow every mandatory measurement. Old production-identical
  // captures remain available if Thorium times out while capturing a polling queue.
  for(const {width,theme} of covers)for(const [kind,url]of [['book',`/books/${b.id}`],['queue','/queue']]){
   await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.goto(origin+url);await page.locator(kind==='book'?'.p0-bookhero .book-cover-shelf':'.p0-job .book-cover-shelf').first().waitFor();
   try{await page.screenshot({path:path.join(out,`reusable-${kind}-${width}-${theme}.png`),fullPage:false,timeout:5000,animations:'disabled'});}
   catch(error){captureFailures.push({kind,width,theme,error:String(error)});fs.writeFileSync(path.join(out,'supplemental-capture-failures.json'),JSON.stringify(captureFailures,null,2));}
  }
  const wire={activity:await api(peer,'GET','/books?sort=activity&limit=2'),title:await api(peer,'GET','/books?sort=title&limit=2&q=游标')};assert.deepEqual(errors,[]);fs.writeFileSync(path.join(out,'review-results.json'),JSON.stringify({source_sha:process.env.SOURCE_SHA,browser:browser.version(),checks,covers,captureFailures,wire,requests,errors},null,2));
 }catch(e){fs.writeFileSync(path.join(out,'review-failure.txt'),String(e)+'\n'+await page.locator('body').innerText());await page.screenshot({path:path.join(out,'review-failure.png'),fullPage:true,timeout:10000}).catch(()=>{});throw e;}finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
