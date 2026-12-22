// Reader remounts may abort and replace a book-default read. Gate the entire
// matching admitted set atomically, retaining identities and cancellation proof.
const bounded=(promise,label)=>new Promise((resolve,reject)=>{const timer=setTimeout(()=>reject(Error(`${label} did not settle in 10s`)),10000);promise.then(v=>{clearTimeout(timer);resolve(v);},e=>{clearTimeout(timer);reject(e);});});
module.exports=async(page,pattern)=>{
 let release,arrive,released=false,serial=0;const requests=[],pending=new Map(),errors=[];
 const gate=new Promise(r=>release=r),arrival=new Promise(r=>arrive=r);
 const failure=request=>{const record=requests.find(r=>r.request===request);if(record){record.canceled=true;record.failure=request.failure()?.errorText;}};page.on('requestfailed',failure);
 const handler=async route=>{
  const record={id:++serial,url:route.request().url(),request:route.request(),state:released?'released-read':'fetching',canceled:false};requests.push(record);
  if(released||route.request().method()!=='GET'){try{await route.continue();record.state='continued';}catch(error){errors.push({error,record});}return;}
  let drained;pending.set(record.id,new Promise(r=>drained=r));
  try{const response=await route.fetch({timeout:10000});record.state='held';arrive();await gate;await route.fulfill({response});record.state='fulfilled';}
  catch(error){record.state='error';errors.push({error,record});arrive();}
  finally{drained();pending.delete(record.id);}
 };
 function propagate(){const failure=errors.find(e=>!e.record.request.failure()?.errorText?.includes('ERR_ABORTED'));if(failure)throw failure.error;}
 await page.route(pattern,handler);
 async function drain(){released=true;release();await bounded(Promise.all([...pending.values()]),'Defaults admitted-set drain');propagate();}
 return{async arrived(){await bounded(arrival,'Defaults arrival');propagate();},release:drain,async stop(){try{await drain();}finally{await page.unroute(pattern,handler);page.off('requestfailed',failure);}},records:()=>requests.map(({request,...record})=>({...record,failure:record.failure??request.failure()?.errorText??null}))};
};
