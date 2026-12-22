const assert=require('node:assert/strict');
const bounded=(promise,label)=>new Promise((resolve,reject)=>{const timer=setTimeout(()=>reject(Error(`${label} did not settle in 10s`)),10000);promise.then(v=>{clearTimeout(timer);resolve(v);},e=>{clearTimeout(timer);reject(e);});});
module.exports=async(page,pattern)=>{
 let arrived,release,drain,failed,admitted=false,request;const errors=[];
 const arrival=new Promise(r=>arrived=r),gate=new Promise(r=>release=r),done=new Promise(r=>drain=r),canceled=new Promise(r=>failed=r);
 const onFailure=r=>{if(r===request)failed(r.failure());};page.on('requestfailed',onFailure);
 const handler=async route=>{
  if(admitted||route.request().method()!=='GET'){try{await route.continue();}catch(e){errors.push({error:e,request:route.request()});}return;}
  admitted=true;request=route.request();try{const response=await route.fetch({timeout:10000});arrived();await gate;await route.fulfill({response});}catch(e){errors.push({error:e,request});arrived();}finally{drain();}
 };
 await page.route(pattern,handler);
 function propagate(){const unexpected=errors.find(e=>!e.request.failure()?.errorText?.includes('ERR_ABORTED'));if(unexpected)throw unexpected.error;}
 return{
  async arrived(){await bounded(arrival,'Scoped read arrival');propagate();},
  async canceled(){const failure=await bounded(canceled,'Scoped read cancellation');assert.ok(failure?.errorText.includes('ERR_ABORTED'));},
  async release(){release();await bounded(done,'Scoped read fulfillment');propagate();},
  async stop(){release();if(admitted)await bounded(done,'Scoped read drain');await page.unroute(pattern,handler);page.off('requestfailed',onFailure);propagate();},
 };
};
