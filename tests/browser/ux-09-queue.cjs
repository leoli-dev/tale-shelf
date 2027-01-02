const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {randomUUID}=require('node:crypto');
const {chromium}=require('playwright-core'),{executablePath,compare}=require('./design-compare.cjs');
const {Evidence}=require('./core-01-evidence.cjs');
const out=process.env.EVIDENCE_DIR,origin='https://gateway',checks=[],requests=[],held=[],geometry=[];
const file=name=>path.join(out,name);
async function api(page,method,endpoint,data,headers={}){const session=await(await page.request.get(origin+'/api/v1/auth/session')).json();const r=await page.request.fetch(origin+'/api/v1'+endpoint,{method,headers:{Origin:origin,'X-CSRF-Token':session.csrf_token,...headers},...(data===undefined?{}:{data})});assert.ok(r.ok(),`${method} ${endpoint}: ${r.status()} ${await r.text()}`);return r.status()===204?null:r.json();}
async function login(page){await page.goto(origin+'/library');await page.getByLabel('用户名',{exact:true}).fill('admin');await page.getByLabel('密码',{exact:true}).fill('synthetic-admin-password');await page.getByRole('button',{name:'登录',exact:true}).click();await page.locator('.library-toolbar').waitFor();}
async function hold(page,pattern){let arrival,release,finish;const arrived=new Promise(r=>arrival=r),gate=new Promise(r=>release=r),finished=new Promise(r=>finish=r);let used=false;const handler=async route=>{if(used)return route.continue();used=true;const response=await route.fetch();const r={url:route.request().url(),status:response.status(),state:'held'};held.push(r);arrival();await gate;try{await route.fulfill({response});r.state='released';}catch(e){r.state='aborted';r.error=String(e);}finish();};await page.route(pattern,handler);return {arrived,async release(){release();if(used)await finished;await page.unroute(pattern,handler);}};}
(async()=>{const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});assert.equal(browser.version(),'138.0.7204.303');let page;const errors=[];try{const context=await browser.newContext({viewport:{width:1440,height:900},deviceScaleFactor:2,colorScheme:'dark',ignoreHTTPSErrors:true});page=await context.newPage();page.on('pageerror',e=>errors.push(String(e)));page.on('request',r=>{if(r.url().includes('/api/v1/'))requests.push({url:r.url(),method:r.method(),at:Date.now()});});await login(page);
 if(process.env.PHASE==='setup'){
  const p=await api(page,'POST','/admin/tts/providers',{kind:'fake',label:'MiniMax',max_concurrency:4,chunk_chars:100});const preset=await api(page,'POST','/admin/tts/presets',{provider_id:p.id,model_key:'fake-fast',voice_key:'fake-low',name:'温柔女声·标准',options:{},enabled:true});
  const books=[],chapters=[],jobs=[];
  for(const title of ['退潮后的邮局','海边的钟表匠']){let b=await api(page,'POST','/books',{title,author:'示例作者'});for(const ct of ['第一章　最后一班渡船','第二章　西堤的石阶']){b=await api(page,'POST',`/books/${b.id}/chapters`,{title:ct},{'If-Match':`"${b.version}"`});}books.push(b);chapters.push(...b.chapters);}
  await api(page,'POST','/queue/pause');
  for(let i=0;i<50;i++){const book=await api(page,'GET',`/books/${books[i%2].id}`),c=book.chapters[i%4<2?0:1];const s=await api(page,'POST',`/chapters/${c.id}/sections`,{title:i===47?'三、灯塔里的人':i===48?'四、六点之前':i===49?'二、异世界·法伊':`${i+1}、合成历史节`,text:'合成队列内容。'.repeat(8)},{'If-Match':`"${c.version}"`});jobs.push(await api(page,'POST',`/sections/${s.id}/generate`,{preset_id:preset.id},{'Idempotency-Key':randomUUID()}));}
  await api(page,'POST','/queue/resume');fs.writeFileSync(file('fixture.json'),JSON.stringify({p,preset,books,chapters,jobs},null,2));return;
 }
 const f=JSON.parse(fs.readFileSync(file('fixture.json')));
 if(process.env.PHASE==='overlap'){await require('./ux-09-overlap.cjs').verify({page,api,f,out,origin});return;}
 if(process.env.PHASE==='live'){await require('./ux-09-live.cjs').verify({page,browser,api,hold,f,out,origin});return;}
 const evidence=new Evidence(browser),pairs=[];evidence.observe(page);
 await page.goto(origin+'/queue');await page.locator('[data-job-id="'+f.jobs[47].id+'"]').waitFor();assert.equal(await page.getByRole('button',{name:'暂停排队',exact:true}).count(),1);
 assert.equal(await page.locator('.p0-job[data-status=completed]').count(),0);assert.equal(await page.locator('.p0-job[data-status=failed]').count(),0);
 const active=(await api(page,'GET','/queue')).active;assert.equal(active.length,3);
 const row=page.locator('[data-job-id="'+f.jobs[47].id+'"]');assert.equal(await row.locator('.queue-section-link').getAttribute('href'),`/books/${active.find(j=>j.id===f.jobs[47].id).book_id}/chapters/${active.find(j=>j.id===f.jobs[47].id).chapter_id}/sections/${f.jobs[47].section_id}`);
 checks.push('Active tab hides legacy recent list and has current book/chapter/section links');
 async function capture(name,design,width,theme='dark') {await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);await page.evaluate(async()=>{await document.fonts.ready;scrollTo(0,0);await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));});await page.mouse.move(0,0);const actual=file(name+'-actual.png');await page.screenshot({path:actual,fullPage:true});geometry.push({name,...await page.evaluate(()=>{const rect=s=>{const n=document.querySelector(s);if(!n)return null;const r=n.getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height}};return {scrollX,scrollY,bodyWidth:document.body.scrollWidth,viewport:innerWidth,main:rect('.queue-page'),filters:rect('.queue-filters'),row:rect('.p0-job'),empty:rect('.queue-empty')};})});pairs.push({name,design:'/design/ui-reference/png/'+design+'.png',actual,viewport:{width,height:width===390?844:900},theme});}
 await capture('queue-active-1440','queue-active-1440',1440);await capture('queue-active-1440-light','queue-active-1440-light',1440,'light');await capture('queue-active-390','queue-active-390',390);
 for(const width of [390,1440]){await page.setViewportSize({width,height:900});await row.locator('.queue-section-link').focus();assert.ok(await row.locator('.queue-section-link').evaluate(n=>n===document.activeElement&&getComputedStyle(n).outlineStyle!=='none'));}
 // A genuine completed-history request is held while a later failed-tab intent wins.
 const stale=await hold(page,'**/api/v1/jobs/history?*status=completed*');await page.getByRole('radio',{name:/已完成/}).check();await stale.arrived;await page.getByRole('radio',{name:/失败/}).check();await page.locator('.p0-job[data-status=failed]').first().waitFor();await stale.release();assert.equal(await page.locator('.p0-job[data-status=completed]').count(),0);checks.push('Held real completed response cannot replace the later failed tab');
 await page.getByRole('radio',{name:/已完成/}).check();await page.locator('.p0-job[data-status=completed]').first().waitFor();assert.equal(await page.locator('.p0-job').count(),20);
 const ids=await page.locator('.p0-job').evaluateAll(ns=>ns.map(n=>n.dataset.jobId));
 await page.locator('.queue-history-more').scrollIntoViewIfNeeded();
 await page.waitForFunction(()=>document.querySelectorAll('.p0-job').length===40);
 const optionsBefore=await page.getByLabel('按书筛选',{exact:true}).locator('option').count();
 const append=await hold(page,'**/api/v1/jobs/history?*cursor=*');
 await page.locator('.queue-history-more').scrollIntoViewIfNeeded();
 await append.arrived;
 const facets=await hold(page,'**/api/v1/jobs/filters*');
 await api(page,'POST',`/jobs/${f.jobs[48].id}/pause`);
 await facets.arrived;
 assert.equal(await page.locator('.p0-job').count(),40);
 assert.equal(await page.getByLabel('按书筛选',{exact:true}).locator('option').count(),optionsBefore);
 await facets.release();
 await append.release();
 await page.waitForFunction(()=>document.querySelectorAll('.p0-job').length===44);
 checks.push('Held append and facet refresh survive genuine queued-to-paused shared polling with forty rows and choices preserved');
 const all=await page.locator('.p0-job').evaluateAll(ns=>ns.map(n=>n.dataset.jobId));
 assert.deepEqual(all.slice(0,20),ids);
 assert.equal(new Set(all).size,44);
 assert.ok(all.includes(f.jobs[43].id));
 assert.ok(!all.includes(f.jobs[44].id));
 checks.push('Actual history pages 20 + 20 + 4; no duplicate ties; 29-day included and 31-day excluded');
 fs.writeFileSync(file('pagination.json'),JSON.stringify({first:ids,all,day29:f.jobs[43].id,day31:f.jobs[44].id},null,2));
 for(const group of await page.locator('.queue-history-group').all()){assert.equal(await group.locator('header .book').count(),1);const sections=await group.locator('.p0-job').count();assert.ok(sections>0);}
 await capture('queue-done-1440','queue-done-1440',1440);await capture('queue-done-390','queue-done-390',390);
 await page.getByLabel('按书筛选',{exact:true}).selectOption(f.books[0].id);await page.waitForFunction(()=>document.querySelectorAll('.p0-job').length>0&&document.querySelectorAll('.p0-job').length<=20);assert.ok(new URL(page.url()).searchParams.get('book'));assert.equal(await page.getByLabel('按章筛选',{exact:true}).isEnabled(),true);await page.getByLabel('按章筛选',{exact:true}).selectOption(f.books[0].chapters[1].id);await page.waitForFunction(()=>new URLSearchParams(location.search).has('chapter'));await page.reload();await page.locator('.p0-job').first().waitFor();assert.equal(await page.getByLabel('按章筛选',{exact:true}).inputValue(),f.books[0].chapters[1].id);checks.push('Book/chapter filters share URL and survive reload');
 await page.getByRole('radio',{name:/进行中/}).check();await page.locator('.queue-empty').waitFor();assert.equal(await page.getByRole('button',{name:'暂停排队',exact:true}).count(),0);assert.equal(await page.locator('[aria-label="来源状态"]').count(),0);await capture('queue-idle-1440','queue-idle-1440',1440);checks.push('Filtered active empty hides global pause control and source pills');
 // Fresh navigation resolves and keyboard follows all three current hierarchy links.
 await page.goto(origin+'/queue');await row.waitFor();await row.locator('.what small a').last().click();await page.locator('.book-page').waitFor();assert.ok(page.url().includes('/chapters/'));await page.goBack();await row.waitFor();await row.locator('.queue-section-link').click();await page.locator('.section-main').waitFor();checks.push('Actual chapter and section navigation and Back preserve queue availability');
 await compare(browser,pairs);assert.deepEqual(errors,[]);fs.writeFileSync(file('checks.json'),JSON.stringify({checks,geometry,requests,held,browser:browser.version(),source:process.env.SOURCE_SHA},null,2));console.log('UX-09 passed: '+checks.length+' groups');
 }catch(e){fs.writeFileSync(file('failure.txt'),e.stack);if(page)await page.screenshot({path:file('failure.png'),fullPage:true}).catch(()=>{});throw e;}finally{fs.writeFileSync(file('requests.json'),JSON.stringify(requests,null,2));fs.writeFileSync(file((process.env.PHASE??'main')+'-requests.json'),JSON.stringify(requests,null,2));fs.writeFileSync(file('held.json'),JSON.stringify(held,null,2));fs.writeFileSync(file((process.env.PHASE??'main')+'-held.json'),JSON.stringify(held,null,2));await browser.close();}})().catch(e=>{console.error(e);process.exitCode=1});
