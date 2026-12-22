const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const origin='https://gateway';
async function marker({page,jobs,api,row,out}){
 const original=jobs.map(j=>j.id),paused=jobs[1],active=jobs[2];
 await api(page,'POST',`/jobs/${paused.id}/pause`);await page.reload();
 const handle=id=>row(page,id).locator('.p0-handle');await handle(active.id).waitFor();
 await handle(active.id).focus();await page.keyboard.press('Space');
 const markers=async()=>page.locator('.drop-after').evaluateAll(ns=>ns.map(n=>({id:n.dataset.jobId,status:n.dataset.status})));
 assert.deepEqual(await markers(),[{id:jobs[0].id,status:'queued'}]);
 assert.equal(await row(page,paused.id).locator('.drop-after').count(),0);
 await page.screenshot({path:path.join(out,'fix-marker-interleaved-paused.png'),fullPage:true});
 await page.keyboard.press('ArrowUp');assert.deepEqual(await markers(),[]);
 await page.keyboard.press('ArrowUp');assert.deepEqual(await markers(),[]);await page.keyboard.press('Enter');
 const expected=[active.id,paused.id,jobs[0].id,...original.slice(3)];
 await page.waitForFunction(id=>document.querySelector('.p0-jobs .p0-job[data-status="queued"]')?.dataset.jobId===id,active.id);
 assert.deepEqual((await api(page,'GET','/queue')).active.map(j=>j.id),expected);
 // First visible row has no target, even with paused work first in backend ranks.
 await api(page,'PUT','/queue/order',{job_ids:[paused.id,...original.filter(id=>id!==paused.id)]});await page.reload();
 await handle(jobs[0].id).focus();await page.keyboard.press('Space');assert.deepEqual(await markers(),[]);await page.keyboard.press('Escape');
 // Pointer movement still commits the complete permutation, including the hidden paused ID.
 const from=await handle(active.id).boundingBox(),to=await row(page,jobs[0].id).boundingBox();
 await page.mouse.move(from.x+22,from.y+22);await page.mouse.down();await page.mouse.move(to.x+50,to.y+2,{steps:12});
 assert.deepEqual(await markers(),[]);assert.equal(await page.locator('[data-status="paused"].drop-after').count(),0);await page.mouse.up();
 const pointerExpected=[paused.id,active.id,jobs[0].id,...original.slice(3)];
 await page.waitForFunction(id=>document.querySelector('.p0-jobs .p0-job[data-status="queued"]')?.dataset.jobId===id,active.id);
 assert.deepEqual((await api(page,'GET','/queue')).active.map(j=>j.id),pointerExpected);
 await api(page,'PUT','/queue/order',{job_ids:original});await api(page,'POST',`/jobs/${paused.id}/resume`);await page.reload();
 fs.writeFileSync(path.join(out,'fix-marker.json'),JSON.stringify({source_sha:process.env.SOURCE_SHA,original,interleaved_paused:paused.id,picked:active.id,visible_target:jobs[0].id,saved_full_permutation:expected,pointer_saved_full_permutation:pointerExpected,first_visible_marker:null,paused_markers:0,keyboard_saved:true,pointer_saved:true,original_restored:true},null,2));
}
async function focused({page,api,provider,book,add,waitJob,out}){
 const wires=[];
 async function request(method,endpoint,data,headers={}){
  const session=await(await page.request.get(origin+'/api/v1/auth/session')).json();
  const response=await page.request.fetch(origin+'/api/v1'+endpoint,{method,headers:{Origin:origin,'X-CSRF-Token':session.csrf_token,...headers},...(data===undefined?{}:{data})});
  const body=response.status()===204?null:await response.json();wires.push({method,endpoint,status:response.status(),body});return{status:response.status(),body};
 }
 await api(page,'POST','/queue/pause');
 const source=await provider(page,'修复专用合成来源',1),b=await book(page,'修复验证合成书');
 let a=await add(page,b,source.fast,'重试身份合成节','唯一身份验证。');
 const generate=`/sections/${a.section_id}/generate`,input={preset_id:source.fast};
 const generateConflict=await request('POST',generate,input,{'Idempotency-Key':'synthetic-fix-semantic-generate'});assert.equal(generateConflict.status,409);assert.equal(generateConflict.body.error.job_id,a.id);
 const variant=await api(page,'POST','/admin/tts/presets',{provider_id:source.p.id,model_key:'fake-fast',voice_key:'fake-low',options:{speed:1.05},name:'不同速度合成预设',enabled:true});
 const different=await api(page,'POST',generate,{preset_id:variant.id},{'Idempotency-Key':'synthetic-fix-different-speed'});assert.equal(different.status,'queued');await api(page,'POST',`/jobs/${different.id}/cancel`);
 await api(page,'POST',`/jobs/${a.id}/cancel`);
 const bjob=await api(page,'POST',generate,input,{'Idempotency-Key':'synthetic-fix-conflict'});
 const conflict=await request('POST',`/jobs/${a.id}/retry`);assert.equal(conflict.status,409);assert.equal(conflict.body.error.code,'JOB_EXISTS');assert.equal(conflict.body.error.job_id,bjob.id);
 assert.equal((await api(page,'GET',`/jobs/${a.id}`)).status,'canceled');
 await api(page,'POST',`/jobs/${bjob.id}/cancel`);
 const race=await Promise.all([request('POST',`/jobs/${a.id}/retry`),request('POST',generate,input,{'Idempotency-Key':'synthetic-fix-race'})]);
 assert.deepEqual(race.map(x=>x.status).sort(),race[0].status===200?[200,409]:[201,409]);
 let active=(await api(page,'GET','/queue')).active.filter(j=>j.provider_id===source.p.id);assert.equal(active.length,1);
 await api(page,'POST',`/jobs/${active[0].id}/cancel`);
 async function rejectDelete(job,status){
  const current=await api(page,'GET',`/admin/tts/providers/${source.p.id}`),endpoint=`/admin/tts/providers/${source.p.id}`;
  const stale=await request('DELETE',endpoint,undefined,{'If-Match':'"999"'});assert.equal(stale.status,412);
  const rejected=await request('DELETE',endpoint,undefined,{'If-Match':`"${current.version}"`});assert.equal(rejected.status,409);assert.equal(rejected.body.error.code,'PROVIDER_IN_USE');
  assert.equal((await api(page,'GET',`/jobs/${job.id}`)).status,status);await api(page,'GET',endpoint);
  const patched=await request('PATCH',endpoint,{label:'维护后的合成来源',secret:'synthetic-corrected-fake-key'},{'If-Match':`"${current.version}"`});assert.equal(patched.status,200);assert.equal(patched.body.has_secret,true);
 }
 const queued=await add(page,b,source.slow,'来源保护合成节','来源保护测试'.repeat(70));await rejectDelete(queued,'queued');
 await api(page,'POST',`/jobs/${queued.id}/pause`);await rejectDelete(queued,'paused');await api(page,'POST',`/jobs/${queued.id}/resume`);
 await api(page,'POST','/queue/resume');await waitJob(page,queued.id,j=>j.status==='running');await rejectDelete(queued,'running');
 const cancel=await request('POST',`/jobs/${queued.id}/cancel`),pause=await request('POST',`/jobs/${queued.id}/pause`);assert.equal(cancel.status,200);assert.equal(pause.status,200);assert.deepEqual(cancel.body,pause.body);
 await waitJob(page,queued.id,j=>j.status==='canceled');
 const retry=await add(page,b,source.slow,'来源重试保护节','测试 [[fail:500]]');await waitJob(page,retry.id,j=>j.status==='retry_wait');await rejectDelete(retry,'retry_wait');await api(page,'POST',`/jobs/${retry.id}/cancel`);
 const completed=await add(page,b,source.fast,'来源删除保留节','保留音频与快照。');const done=await waitJob(page,completed.id,j=>j.status==='completed');
 const current=await api(page,'GET',`/admin/tts/providers/${source.p.id}`);const deleted=await request('DELETE',`/admin/tts/providers/${source.p.id}`,undefined,{'If-Match':`"${current.version}"`});assert.equal(deleted.status,204);
 assert.equal((await request('GET',`/admin/tts/providers/${source.p.id}`)).status,404);assert.equal((await request('GET',`/jobs/${done.id}`)).status,404);
 fs.writeFileSync(path.join(out,'fix-http.json'),JSON.stringify({source_sha:process.env.SOURCE_SHA,semantic_generate_conflict:generateConflict,different_speed_admitted:different,duplicate_retry:conflict,race,provider:source.p.id,retained:done,wires},null,2));
}
module.exports={marker,focused};
