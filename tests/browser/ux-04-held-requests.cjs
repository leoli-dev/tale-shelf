const assert=require('node:assert/strict');
function latch(){let resolve;const promise=new Promise(r=>resolve=r);return {resolve,promise,wait:()=>new Promise((done,reject)=>{const timer=setTimeout(()=>reject(Error('Held request did not arrive/drain in 10s')),10000);promise.then(value=>{clearTimeout(timer);done(value);});})};}
async function traceBookmarkDispatch(page){
 await page.addInitScript(()=>{
  if(window.__ux04DispatchInstalled)return;window.__ux04DispatchInstalled=true;
  const original=window.fetch;let serial=0;
  window.fetch=function(input,options){
   const request=new Request(input,options),url=new URL(request.url);
   if(request.method==='GET'&&url.pathname==='/api/v1/bookmarks'&&url.searchParams.has('section_id')){
    const main=document.querySelector('.section-main');
    request.headers.set('X-UX04-Dispatch',JSON.stringify({id:++serial,route:location.pathname,selector:new URLSearchParams(location.search).get('revision')??'',body:{path:main?.getAttribute('data-reader-path'),revision:main?.getAttribute('data-reader-revision'),current:main?.getAttribute('data-reader-current'),selector:main?.getAttribute('data-reader-selector')},at:performance.now()}));
    return original.call(this,request);
   }
   return original.call(this,input,options);
  };
 });
}
async function holdBookmarkRead(page,{section,pathname,revision,selector='',requireSelector=true}){
 const arrival=latch(),gate=latch(),drained=latch(),record={candidates:0,admissions:0,fulfilled:false};let error,registered=true;
 const handler=async route=>{
  const request=route.request(),url=new URL(request.url());let dispatch;
  try{dispatch=JSON.parse(request.headers()['x-ux04-dispatch']??'null');}catch{}
  const matches=request.method()==='GET'&&url.searchParams.get('section_id')===section&&url.searchParams.get('order')==='position'&&url.searchParams.get('limit')==='100'&&!url.searchParams.has('cursor')&&dispatch?.route===pathname&&dispatch.selector===selector&&dispatch.body.path===pathname&&dispatch.body.revision===revision&&(!requireSelector||dispatch.body.selector===selector);
  if(!matches){await route.continue();return;}
  // No await separates matching, counting and claiming this dispatch identity.
  record.candidates++;if(record.admissions){await route.continue();return;}record.admissions=1;record.request={url:request.url(),method:request.method(),dispatch};
  try{const response=await route.fetch({timeout:10000});record.response={status:response.status(),ids:(await response.json()).items.map(b=>b.id)};arrival.resolve();await gate.promise;await route.fulfill({response});record.fulfilled=true;}catch(cause){error=cause;arrival.resolve();}finally{drained.resolve();}
 };
 await page.route('**/api/v1/bookmarks?**',handler);
 return {record,async wait(){await arrival.wait();if(error)throw error;},async release(){gate.resolve();await drained.wait();if(error)throw error;assert.equal(record.admissions,1);assert.equal(record.candidates,1);assert.equal(record.fulfilled,true);},async stop(){gate.resolve();if(record.admissions)await drained.wait();if(registered){registered=false;await page.unroute('**/api/v1/bookmarks?**',handler);}if(error)throw error;}};
}
async function holdText(page,section,revision){
 const arrival=latch(),gate=latch(),drained=latch(),record={admissions:0,fulfilled:false};let error;
 const handler=async route=>{const request=route.request(),url=new URL(request.url());if(request.method()!=='GET'||url.searchParams.get('revision_id')!==revision||record.admissions){await route.continue();return;}record.admissions++;try{const response=await route.fetch({timeout:10000});arrival.resolve();await gate.promise;await route.fulfill({response});record.fulfilled=true;}catch(cause){error=cause;arrival.resolve();}finally{drained.resolve();}};
 const pattern=`**/api/v1/sections/${section}/text?**`;await page.route(pattern,handler);
 return {record,async wait(){await arrival.wait();if(error)throw error;},async release(){gate.resolve();await drained.wait();if(error)throw error;},async stop(){gate.resolve();if(record.admissions)await drained.wait();await page.unroute(pattern,handler);if(error)throw error;}};
}
module.exports={traceBookmarkDispatch,holdBookmarkRead,holdText};
