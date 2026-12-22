const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
function deferred(){let release;const promise=new Promise(resolve=>release=resolve);return{promise,release};}
async function until(check,label){for(let i=0;i<1500;i++){if(await check())return;await new Promise(resolve=>setTimeout(resolve,20));}assert.fail(`Timed out: ${label}`);}
module.exports=async function resume({page,evidence,api,nav,fixture,root,width,out,origin}){
 const faultPath='01_第一章　最后一班渡船/001_红灯熄灭之前.txt';
 const binding=deferred(),first=deferred(),held=deferred(),live=new Set(),gateErrors=[];
 let stopping=false,handlers=0,peak=0;
 const trace={faultPath,initialRequests:[],forwarded:[],aborted:[],resumeRequests:[]};
 const save=()=>fs.writeFileSync(path.join(out,`resume-${width}.json`),JSON.stringify(trace,null,2));
 const pattern='**/api/v1/imports/*/files/*';
 const track=request=>{if(request.method()==='PUT'&&/\/api\/v1\/imports\/[^/]+\/files\/\d+$/.test(new URL(request.url()).pathname)){live.add(request);peak=Math.max(peak,live.size);}};
 const terminal=request=>live.delete(request);
 page.on('request',track);page.on('requestfinished',terminal);page.on('requestfailed',terminal);
 const gate=async route=>{
  if(route.request().method()!=='PUT')return route.continue();
  handlers++;
  try{
   const {draft,initial,fault}=await binding.promise,idx=Number(new URL(route.request().url()).pathname.split('/').at(-1)),file=draft.files.find(f=>f.idx===idx);
   assert.ok(file);assert.equal(new URL(route.request().url()).pathname,`/api/v1/imports/${draft.id}/files/${idx}`);
   trace.initialRequests.push({idx,path:file.rel_path});
   await(initial.has(idx)?first.promise:held.promise);
   if(stopping){trace.aborted.push({idx,path:file.rel_path});await route.abort('aborted').catch(()=>{});}
   else{
    assert.ok(initial.has(idx),'only the explicit initial files may pass before reload');
    const headers={...route.request().headers()};if(idx===fault.idx)headers['x-content-sha256']='0'.repeat(64);
    trace.forwarded.push({idx,path:file.rel_path,fault:idx===fault.idx});await route.continue({headers});
   }
  }catch(error){gateErrors.push(error.message);}finally{handlers--;save();}
 };
 await page.route(pattern,gate);
 const created=page.waitForResponse(r=>r.url()===origin+'/api/v1/imports'&&r.request().method()==='POST');
 await page.getByRole('button',{name:'开始上传',exact:true}).click();const draft=await(await created).json();
 const fault=draft.files.find(f=>f.rel_path===faultPath);assert.ok(fault);assert.equal(fault.idx,0);
 const initial=new Set(draft.files.slice(0,3).map(f=>f.idx));assert.ok(initial.has(fault.idx));trace.manifestId=draft.id;trace.faultIndex=fault.idx;trace.initialIndices=[...initial];binding.release({draft,initial,fault});
 await page.waitForURL('**/import/*');await page.getByRole('heading',{name:'上传',exact:true}).waitFor();
 await until(()=>trace.initialRequests.length===3,'three initial uploads held');
 await nav(page,'设置');await page.getByRole('heading',{name:'修改密码',exact:true}).waitFor();first.release();
 await page.waitForFunction(()=>document.querySelector('.import-status')?.textContent.includes('2/22'));
 const preReload=await api(page,'GET',`/imports/${draft.id}`);
 for(const file of preReload.files){assert.equal(file.status,file.idx===fault.idx?'failed':initial.has(file.idx)?'ready':'pending',`pre-reload identity ${file.idx} ${file.rel_path}`);}
 assert.equal(preReload.files.find(f=>f.idx===fault.idx).error_code,'CONTENT_MISMATCH');
 await nav(page,'书库');await page.locator(`a[href="/import/${draft.id}"]`).filter({hasText:/有未完成的导入/}).click();await page.getByRole('heading',{name:'上传',exact:true}).waitFor();
 // Freeze every route before reload. Held requests are aborted, never released
 // to the server, and the gate remains installed until the old document and
 // all tracked requests/handlers have settled.
 const errorsBeforeAbort=evidence.errors.length;stopping=true;held.release();
 await until(()=>handlers===0&&live.size===0,'held uploads aborted before reload');await page.reload();await page.getByRole('heading',{name:'上传',exact:true}).waitFor();
 await until(()=>handlers===0&&live.size===0,'old upload routes terminal after reload');await page.unroute(pattern,gate);
 page.off('request',track);page.off('requestfinished',terminal);page.off('requestfailed',terminal);
 assert.deepEqual(gateErrors,[]);assert.ok(peak<=3);assert.deepEqual(trace.forwarded.map(f=>f.idx).sort((a,b)=>a-b),[...initial].sort((a,b)=>a-b));
 const controlledErrors=evidence.errors.splice(errorsBeforeAbort);assert.ok(controlledErrors.every(e=>/Failed to load resource.*ERR_ABORTED/.test(e)));evidence.expectedHttp.push(...controlledErrors);
 const before=await api(page,'GET',`/imports/${draft.id}`);assert.deepEqual(before.files,preReload.files);assert.deepEqual(before.counts,preReload.counts);
 trace.beforeReselect=before.files.map(({idx,rel_path,status,error_code})=>({idx,path:rel_path,status,error_code}));trace.peakUploads=peak;trace.routesTerminalBeforeReselect=true;save();
 const mismatchRoot=fixture(`/tmp/core03-mismatch-${width}/退潮后的邮局`),badPath=path.join(mismatchRoot,faultPath),bad=fs.readFileSync(badPath);bad[bad.length-1]^=1;fs.writeFileSync(badPath,bad);
 const matched=before.files.filter(f=>['pending','failed'].includes(f.status)&&f.idx!==fault.idx).map(f=>f.idx).sort((a,b)=>a-b);assert.equal(matched.length,19);trace.expectedMatchedUnresolved=matched;
 let phase='before-consent';const observe=request=>{if(request.method()==='PUT'&&request.url().includes(`/imports/${draft.id}/files/`)){trace.resumeRequests.push({idx:Number(new URL(request.url()).pathname.split('/').at(-1)),phase});save();}};page.on('request',observe);
 await page.getByLabel('重新选择文件夹',{exact:true}).setInputFiles(mismatchRoot);await page.getByRole('button',{name:'继续上传匹配的文件',exact:true}).waitFor();assert.deepEqual(trace.resumeRequests,[]);
 for(const button of await page.getByRole('button',{name:'重试',exact:true}).all())assert.equal(await button.isDisabled(),true);
 await page.getByRole('button',{name:'重试',exact:true}).first().evaluate(n=>n.click());assert.deepEqual(trace.resumeRequests,[]);await evidence.matrix(page,'resume-mismatch');assert.deepEqual(trace.resumeRequests,[]);
 phase='confirmed-matching';await page.getByRole('button',{name:'继续上传匹配的文件',exact:true}).click();await page.getByText('需要选择编码',{exact:true}).waitFor();await page.waitForFunction(()=>document.querySelector('.p0-savebar .grow').textContent.includes('还有 2 个文件没有就绪'));
 assert.deepEqual(trace.resumeRequests.map(r=>r.idx).sort((a,b)=>a-b),matched);assert.ok(trace.resumeRequests.every(r=>r.phase==='confirmed-matching'));
 const afterConsent=await api(page,'GET',`/imports/${draft.id}`);assert.equal(afterConsent.files.find(f=>f.idx===fault.idx).status,'failed');assert.equal(afterConsent.files.find(f=>f.idx===fault.idx).error_code,'CONTENT_MISMATCH');assert.equal(afterConsent.counts.pending,0);trace.afterConsent=afterConsent.files.map(({idx,rel_path,status})=>({idx,path:rel_path,status}));
 phase='corrected-source';await page.getByLabel('重新选择文件夹',{exact:true}).setInputFiles(root);await page.waitForFunction(()=>document.querySelector('.p0-savebar .grow').textContent.includes('还有 1 个文件没有就绪'));
 page.off('request',observe);assert.deepEqual(trace.resumeRequests.filter(r=>r.phase==='corrected-source').map(r=>r.idx),[fault.idx]);assert.equal(trace.resumeRequests.length,20);assert.equal(trace.resumeRequests.filter(r=>r.phase==='before-consent').length,0);
 const final=await api(page,'GET',`/imports/${draft.id}`);assert.equal(final.files.find(f=>f.idx===fault.idx).status,'ready');assert.equal(final.counts.ready,21);assert.equal(final.counts.needs_encoding,1);trace.finalCounts=final.counts;save();
 return{draft,peak,resumeUploads:trace.resumeRequests.length};
};
