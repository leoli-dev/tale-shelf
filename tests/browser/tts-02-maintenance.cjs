const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
async function maintenance({page,api,provider,book,add,waitJob,out}) {
 const cases=[];
 for(const marker of ['auth','offline']) {
  await api(page,'POST','/queue/pause');
  const source=await provider(page,`配置竞态合成 ${marker}`,1),b=await book(page,`配置竞态验证书 ${marker}`);
  const endpoint=`/admin/tts/providers/${source.p.id}`;
  const original=await api(page,'PATCH',endpoint,{secret:'synthetic-old-key'},{'If-Match':`"${source.p.version}"`});
  const unrelated=await add(page,b,source.slow,`独立继续 ${marker}`,'独立任务'.repeat(25));await api(page,'POST',`/jobs/${unrelated.id}/pause`);
  const old=await add(page,b,source.slow,`旧配置尝试 ${marker}`,'合'.repeat(100)+`\n后续测试 [[fail:${marker}]]`);
  await api(page,'POST','/queue/resume');
  const inFlight=await waitJob(page,old.id,j=>j.status==='running'&&j.chunks_total===2&&j.chunks_done===0);
  const corrected=await api(page,'PATCH',endpoint,{secret:'synthetic-corrected-key'},{'If-Match':`"${original.version}"`});
  assert.equal(corrected.version,original.version+1);assert.equal(corrected.health_status,'ok');
  await api(page,'POST',endpoint+'/test');
  await api(page,'POST',`/jobs/${unrelated.id}/resume`);
  await waitJob(page,unrelated.id,j=>j.status==='running');
  const requeued=await api(page,'GET',`/jobs/${old.id}`),eligible=await api(page,'GET',endpoint);
  assert.equal(eligible.version,corrected.version);assert.equal(eligible.health_status,'ok');
  assert.equal(requeued.status,'queued');assert.equal(requeued.chunks_done,1);assert.equal(requeued.attempts,0);assert.equal(requeued.error_code,null);
  // Hold the requeued job while the independently ranked slow job completes.
  const held=await api(page,'POST',`/jobs/${old.id}/pause`);assert.equal(held.status,'paused');
  const done=await waitJob(page,unrelated.id,j=>j.status==='completed');assert.ok(done.result_rendition_id);
  assert.equal((await api(page,'GET',endpoint)).health_status,'ok');
  // A fresh claim under the corrected version still honors an ordinary current error.
  await api(page,'POST',`/jobs/${old.id}/resume`);
  const currentFailure=await waitJob(page,old.id,j=>j.status==='queued'&&j.error_code===(marker==='auth'?'AUTH':'OFFLINE'));
  assert.equal(currentFailure.chunks_done,1);assert.equal(currentFailure.attempts,0);
  let currentHealth=await api(page,'GET',endpoint);
  const health=marker==='auth'?'auth_failed':'offline';
  for(let i=0;currentHealth.health_status!==health&&i<100;i++){await new Promise(r=>setTimeout(r,40));currentHealth=await api(page,'GET',endpoint);}
  assert.equal(currentHealth.health_status,health);assert.equal(currentHealth.version,corrected.version);
  await api(page,'POST',`/jobs/${old.id}/pause`);
  await waitJob(page,old.id,j=>j.status==='paused');
  cases.push({marker,provider_id:source.p.id,old_job_id:old.id,unrelated_job_id:unrelated.id,original_version:original.version,corrected_version:corrected.version,inFlight,corrected,requeued,eligible,held,unrelated_completed:done,currentFailure,currentHealth});
  fs.writeFileSync(path.join(out,'maintenance.json'),JSON.stringify({source_sha:process.env.SOURCE_SHA,cases},null,2));
 }
 console.log('Pinned Thorium maintenance: stale Auth/Offline requeued, progress retained, corrected source eligible and unrelated jobs completed; fresh current errors still park');
}
module.exports={maintenance};
