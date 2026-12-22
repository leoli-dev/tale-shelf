const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core'),{executablePath,compare}=require('./design-compare.cjs'),{Evidence}=require('./core-01-evidence.cjs');
const {warningMatrix,badgeMatrix}=require('./tts-02-contrast.cjs');
const {tabletEvidence}=require('./tts-02-tablet.cjs');
const {marker,focused}=require('./tts-02-fixes.cjs');
const {maintenance}=require('./tts-02-maintenance.cjs');
const origin='https://gateway',out=process.env.EVIDENCE_DIR;
async function api(page,method,endpoint,data,headers={}){const session=await(await page.request.get(origin+'/api/v1/auth/session')).json();const r=await page.request.fetch(origin+'/api/v1'+endpoint,{method,headers:{Origin:origin,'X-CSRF-Token':session.csrf_token,...headers},...(data===undefined?{}:{data})});assert.ok(r.ok(),`${method} ${endpoint}: ${r.status()} ${await r.text()}`);return r.status()===204?null:r.json();}
async function login(page){await page.goto(origin+'/library');await page.getByLabel('用户名',{exact:true}).fill('admin');await page.getByLabel('密码',{exact:true}).fill('synthetic-admin-password');await page.getByRole('button',{name:'登录',exact:true}).click();await page.locator('.library-toolbar').waitFor();}
async function waitJob(page,id,predicate,timeout=30000){const start=Date.now();while(Date.now()-start<timeout){const j=await api(page,'GET',`/jobs/${id}`);if(predicate(j))return j;await new Promise(r=>setTimeout(r,100));}throw Error('job condition timed out '+id);}
async function provider(page,label,concurrency){const p=await api(page,'POST','/admin/tts/providers',{kind:'fake',label,max_concurrency:concurrency,chunk_chars:100});const models=(await api(page,'GET',`/admin/tts/providers/${p.id}/models`)).items;const presets={};for(const m of models){const preset=await api(page,'POST','/admin/tts/presets',{provider_id:p.id,name:label+' '+m.model_key,model_key:m.model_key,voice_key:'fake-low',options:{},enabled:true});presets[m.model_key]=preset.id;}return{p,fast:presets['fake-fast'],slow:presets['fake-slow']};}
async function book(page,title){const b=await api(page,'POST','/books',{title});const c=await api(page,'POST',`/books/${b.id}/chapters`,{title:'第一章　合成测试'},{'If-Match':`"${b.version}"`});const session=await(await page.request.get(origin+'/api/v1/auth/session')).json();const r=await page.request.put(origin+`/api/v1/books/${b.id}/cover`,{headers:{Origin:origin,'X-CSRF-Token':session.csrf_token,'If-Match':`"${c.version}"`},multipart:{image:{name:'synthetic-cover.webp',mimeType:'image/webp',buffer:fs.readFileSync('/design/v2-glass/covers/cover-river.webp')}}});assert.ok(r.ok(),await r.text());return{book:b.id,chapter:c.chapters[0].id};}
async function add(page,b,model,title,text){const book=await api(page,'GET',`/books/${b.book}`),c=book.chapters.find(c=>c.id===b.chapter);const s=await api(page,'POST',`/chapters/${b.chapter}/sections`,{title,text},{'If-Match':`"${c.version}"`});return api(page,'POST',`/sections/${s.id}/generate`,{preset_id:model},{'Idempotency-Key':`synthetic-${s.id}`});}
const row=(page,id)=>page.locator(`[data-job-id="${id}"]`);
(async()=>{fs.mkdirSync(out,{recursive:true});const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});assert.match(browser.version(),/^138\./);try{
 const context=await browser.newContext({viewport:{width:1440,height:900},deviceScaleFactor:2,ignoreHTTPSErrors:true,colorScheme:'dark'}),page=await context.newPage();await login(page);
 if(process.env.PHASE==='maintenance'){
  await maintenance({page,api,provider,book,add,waitJob,out});
 }else if(process.env.PHASE==='seed'){
  const source=await provider(page,'合成来源',1),b=await book(page,'合成测试书');await api(page,'POST','/queue/pause');const jobs=[];
  for(const [title,model,text]of [['一、已完成',source.fast,'合成完成测试。'],['二、运行中取消',source.slow,'运行取消测试'.repeat(200)],['三、租约恢复',source.slow,'租约恢复测试'.repeat(300)],['四、单独暂停',source.slow,'单独暂停测试'.repeat(150)],['五、错误请求',source.slow,'测试 [[fail:invalid]]'],['六、等待重试',source.slow,'测试 [[fail:500]]']])jobs.push(await add(page,b,model,title,text));
  await page.goto(origin+'/queue');await page.getByRole('button',{name:'继续排队',exact:true}).waitFor();
  await marker({page,jobs,api,row,out});
  // Keyboard Home/Enter places retry first, then pointer places the invalid request after it.
  const handle=row(page,jobs[5].id).getByRole('button',{name:'移动 六、等待重试',exact:true});await handle.focus();await page.keyboard.press('Space');for(let i=0;i<5;i++)await page.keyboard.press('ArrowUp');await page.keyboard.press('Enter');
  await page.waitForFunction(id=>document.querySelector('.p0-jobs .p0-job')?.dataset.jobId===id,jobs[5].id);
  const from=await row(page,jobs[4].id).locator('.p0-handle').boundingBox(),to=await row(page,jobs[5].id).boundingBox();await page.mouse.move(from.x+22,from.y+22);await page.mouse.down();await page.mouse.move(to.x+50,to.y+to.height-2,{steps:12});await page.mouse.up();
  await page.waitForFunction(id=>document.querySelectorAll('.p0-jobs .p0-job')[1]?.dataset.jobId===id,jobs[4].id);
  await row(page,jobs[3].id).getByRole('button',{name:'暂停 四、单独暂停',exact:true}).click();await row(page,jobs[3].id).getByRole('button',{name:'继续 四、单独暂停',exact:true}).waitFor();
  const order=(await api(page,'GET','/queue')).active.filter(j=>j.status!=='paused').map(j=>j.id);assert.deepEqual(order,[jobs[5].id,jobs[4].id,jobs[0].id,jobs[1].id,jobs[2].id]);
  await page.getByRole('button',{name:'继续排队',exact:true}).click();await waitJob(page,jobs[1].id,j=>j.status==='running');
  assert.equal((await api(page,'GET',`/jobs/${jobs[0].id}`)).status,'completed');assert.equal((await api(page,'GET',`/jobs/${jobs[4].id}`)).status,'failed');assert.equal((await api(page,'GET',`/jobs/${jobs[5].id}`)).status,'retry_wait');
  await row(page,jobs[1].id).getByRole('button',{name:'取消 二、运行中取消',exact:true}).click();const cancel=await api(page,'GET',`/jobs/${jobs[1].id}`);const latePause=await api(page,'POST',`/jobs/${jobs[1].id}/pause`);assert.deepEqual(cancel,latePause);await waitJob(page,jobs[1].id,j=>j.status==='canceled');
  const partial=await waitJob(page,jobs[2].id,j=>j.chunks_done>=2);
  const cancelSource=await provider(page,'崩溃取消合成来源',1);await api(page,'PATCH',`/admin/tts/providers/${cancelSource.p.id}`,{chunk_chars:500},{'If-Match':`"${cancelSource.p.version}"`});
  const cancelRecovery=await add(page,b,cancelSource.slow,'崩溃时取消保持','崩溃取消验证'.repeat(200));await waitJob(page,cancelRecovery.id,j=>j.chunks_done>=1);await new Promise(r=>setTimeout(r,200));
  const acceptedCancel=await api(page,'POST',`/jobs/${cancelRecovery.id}/cancel`);assert.deepEqual(await api(page,'POST',`/jobs/${cancelRecovery.id}/pause`),acceptedCancel);
  fs.writeFileSync(path.join(out,'runtime-state.json'),JSON.stringify({jobs,source,b,recovery:jobs[2].id,partial,cancelRecovery,acceptedCancel,source_sha:process.env.SOURCE_SHA},null,2));
  await page.screenshot({path:path.join(out,'runtime-before-crash.png'),fullPage:true});console.log('six actual API jobs; pause, keyboard and pointer reorder, ranked execution, running cancel and retries passed; recovery job has '+partial.chunks_done+' completed chunks');
 }else if(process.env.PHASE==='focused'){
  await focused({page,api,provider,book,add,waitJob,out});
 }else{
  const state=JSON.parse(fs.readFileSync(path.join(out,'runtime-state.json')));const before=JSON.parse(fs.readFileSync(path.join(out,'recovery-before.json')));
  const canceledRecovery=await waitJob(page,state.cancelRecovery.id,j=>j.status==='canceled',100000);assert.equal(canceledRecovery.chunks_done,0);assert.equal(canceledRecovery.result_rendition_id,null);fs.writeFileSync(path.join(out,'fix-cancel-recovery-after.json'),JSON.stringify(canceledRecovery,null,2));
  const recovered=await waitJob(page,state.recovery,j=>j.status==='completed',100000);assert.equal(recovered.chunks_done,recovered.chunks_total);assert.ok(recovered.chunks_done>=before.length);fs.writeFileSync(path.join(out,'recovery-after.json'),JSON.stringify(recovered,null,2));
  // Fresh actual two-worker load on a separate fake source; source concurrency is four.
  const parallel=await provider(page,'并行合成来源',4),pb=await book(page,'并行测试书'),parallelJobs=[];for(let i=0;i<20;i++)parallelJobs.push(await add(page,pb,parallel.slow,`并行节 ${i+1}`,'多进程测试'.repeat(20)));
  const completedParallel=await Promise.all(parallelJobs.map(j=>waitJob(page,j.id,x=>x.status==='completed',45000)));assert.equal(new Set(completedParallel.map(j=>j.result_rendition_id)).size,20);
  const samples=fs.readFileSync(path.join(out,'runtime-samples.jsonl'),'utf8').trim().split('\n').map(s=>JSON.parse(s));const owners=new Set();let max=0;for(const sample of samples){const running=sample.running.filter(j=>j.provider_id===parallel.p.id);max=Math.max(max,running.length);assert.ok(running.length<=4);for(const j of running)owners.add(j.lease_owner.split(':')[0]);}assert.equal(owners.size,2);assert.ok(max>=2);
  fs.writeFileSync(path.join(out,'multi-worker.json'),JSON.stringify({containers:fs.readFileSync(path.join(out,'worker-containers.txt'),'utf8'),owners:[...owners],max_running:max,jobs:parallelJobs.map(j=>j.id),renditions:completedParallel.map(j=>j.result_rendition_id),completed:20},null,2));
  await require('./tts-02-ux09.cjs').verify({page,api,add,waitJob,row,state,browser,out});
  const live=await api(page,'GET','/queue');await warningMatrix(page,live,out);await badgeMatrix(page,out,async fixture=>{const current=await api(page,'GET',`/books/${state.b.book}`),session=await(await page.request.get(origin+'/api/v1/auth/session')).json(),image=fixture==='bright'?'cover-river.webp':'cover-moon.webp';const response=await page.request.put(origin+`/api/v1/books/${state.b.book}/cover`,{headers:{Origin:origin,'X-CSRF-Token':session.csrf_token,'If-Match':`"${current.version}"`},multipart:{image:{name:image,mimeType:'image/webp',buffer:fs.readFileSync('/design/v2-glass/covers/'+image)}}});assert.ok(response.ok(),await response.text());});
  fs.writeFileSync(path.join(out,'functional.json'),JSON.stringify({source_sha:process.env.SOURCE_SHA,browser:browser.version(),dsf:2,six_job_flow:true,keyboard_and_pointer_reorder:true,lease_recovery:true,multiworker20:true,visual_contract:'UX-09 tabs and hierarchy links replace retired simultaneous recent list; six locked pairs covered by UX-09 suite'},null,2));
  console.log('Thorium queue runtime, multiworker recovery and UX-09 tab verification passed');

 }
 await context.close();
}finally{await browser.close();}})().catch(e=>{console.error(e.stack);process.exit(1);});
