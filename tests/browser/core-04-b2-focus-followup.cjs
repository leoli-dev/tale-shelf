const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
module.exports=async({page,api,origin,width})=>{
 const records=[];
 for(const theme of ['dark','light']){
  await page.emulateMedia({colorScheme:theme});let b=await api(page,'POST','/books',{title:`合成焦点 ${width} ${theme}`});
  for(const title of ['合成甲章','合成乙章'])b=await api(page,'POST',`/books/${b.id}/chapters`,{title},{'If-Match':`"${b.version}"`});const a=b.chapters[0].id,d=b.chapters[1].id;
  const create=async(c,title)=>{const current=(await api(page,'GET',`/books/${b.id}`)).chapters.find(v=>v.id===c);return api(page,'POST',`/chapters/${c}/sections`,{title,text:'合成正文'},{'If-Match':`"${current.version}"`});};
  const a1=await create(a,'甲一'),moving=await create(a,'甲二'),other=await create(d,'乙一'),tail=await create(d,'乙二');const url=`${origin}/books/${b.id}`,handle=id=>page.locator(`[data-reorder-id="${id}"]`);
  const order=async()=> (await api(page,'GET',`/books/${b.id}`)).chapters.map(c=>({id:c.id,items:c.sections.map(s=>s.id)}));
  const reset=async()=>{await page.goto(url);await page.locator('.p0-actions button[aria-haspopup=menu]').click();await page.getByRole('menuitem',{name:'调整顺序',exact:true}).click();await handle(moving.id).waitFor();};
  const preview=async(direction,title)=>{const close=page.getByRole('button',{name:`折叠 ${title}`,exact:true});if(await close.count())await close.click();await handle(moving.id).focus();await page.keyboard.press('Enter');await page.keyboard.press(direction);await page.waitForFunction(id=>{const h=document.querySelector(`[data-reorder-id="${id}"]`);return h===document.activeElement&&h.getAttribute('aria-pressed')==='true';},moving.id);};
  await reset();const initial=await order(),shortPresses=[];
  for(const duration of [0,25,110]){await preview('ArrowDown','合成乙章');await handle(other.id).scrollIntoViewIfNeeded();const r=await handle(other.id).boundingBox();await page.mouse.move(r.x+r.width/2,r.y+r.height/2);await page.mouse.down();if(duration)await page.waitForTimeout(duration);await page.mouse.up();await page.waitForFunction(id=>document.activeElement===document.querySelector(`[data-reorder-id="${id}"]`)&&!document.querySelector('.p0-handle[aria-pressed="true"]'),other.id);await page.locator('.p0-live').filter({hasText:'没有移动'}).waitFor();assert.deepEqual(await order(),initial);shortPresses.push({duration,clickedFocus:true,previewCancelled:true,unchangedOrder:true});}
  const commits=[];
  // Hold the real successful response until the transient source handle is
  // disabled; release only after that state is observed, without timing guesses.
  const heldTrace=[];
  const bounded=(promise,label)=>{let timer;return Promise.race([promise,new Promise((_,reject)=>{timer=setTimeout(()=>reject(Error('B2 '+width+'/'+theme+' '+label+' timed out')),30000);})]).finally(()=>clearTimeout(timer));};
  const heldCommit=async(direction,title,group,deliberate)=>{
   let release,received,rejectArrival,complete,failed;
   const gate=new Promise(r=>release=r),arrived=new Promise((r,j)=>{received=r;rejectArrival=j;}),drained=new Promise((r,j)=>{complete=r;failed=j;});
   // The original promises still reject at their bounded awaits; observe early
   // route failures while preview itself is waiting, rather than orphaning them.
   void arrived.catch(()=>{});void drained.catch(()=>{});
   let writes=0;const trace={direction,title,group,deliberate:deliberate??null,phase:'register',requests:[]};heldTrace.push(trace);
   const saveTrace=()=>fs.writeFileSync(path.join(process.env.EVIDENCE_DIR,'b2-held-'+width+'-'+theme+'.json'),JSON.stringify(heldTrace,null,2));
   const endpoint='**/api/v1/sections/'+moving.id+'/move*',observe=request=>{if(request.method()==='POST'&&new URL(request.url()).pathname==='/api/v1/sections/'+moving.id+'/move'){trace.requests.push({url:request.url(),body:request.postData(),at:Date.now()});saveTrace();}};
   const handler=async route=>{
    if(route.request().method()!=='POST')return route.continue();
    writes++;trace.writes=writes;trace.phase='fetch';saveTrace();
    try{
     const response=await route.fetch({timeout:20000});trace.status=response.status();assert.equal(response.status(),200);
     trace.phase='held';saveTrace();received();await bounded(gate,'hold release');
     await route.fulfill({response});trace.phase='delivered';saveTrace();complete();
    }catch(error){trace.routeError=String(error);saveTrace();rejectArrival(error);failed(error);await route.abort('failed').catch(()=>{});}
   };
   page.on('request',observe);
   await page.route(endpoint,handler);
   try{
    // Register before pickup as well as drop, so a request cannot escape the hold.
    trace.phase='preview';saveTrace();await preview(direction,title);assert.equal(writes,0,'pickup/preview must not write');
    trace.phase='drop';saveTrace();await page.keyboard.press('Enter');await bounded(arrived,'response arrival');
    await page.waitForFunction(id=>document.querySelector('[data-reorder-id="'+id+'"]')?.disabled,moving.id);assert.equal(await handle(moving.id).isDisabled(),true);
    if(deliberate==='focus')await page.locator('#book-search').focus();
    if(deliberate==='navigate'){await page.locator('#book-search').click();await page.waitForURL(origin+'/library?search=1');await page.waitForFunction(()=>document.activeElement===document.getElementById('library-search'));}
    release();await bounded(drained,'response drain');
    if(deliberate==='navigate'){await page.locator('.library-toolbar').waitFor();await page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));assert.equal(await page.getByRole('searchbox').evaluate(n=>n===document.activeElement),true);}
    else{await page.waitForFunction(({id,group})=>{const h=document.querySelector('[data-reorder-id="'+id+'"]');return h&&!h.disabled&&h.getAttribute('aria-pressed')==='false'&&h.closest('[data-drop-group]').dataset.dropGroup===group;},{id:moving.id,group});if(deliberate==='focus'){await page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));assert.equal(await page.locator('#book-search').evaluate(n=>n===document.activeElement),true);}else await page.waitForFunction(id=>document.activeElement===document.querySelector('[data-reorder-id="'+id+'"]'),moving.id);}
    assert.equal(writes,1);const persisted=await order();assert.equal(persisted.find(g=>g.id===group).items.includes(moving.id),true);trace.phase='verified';saveTrace();return{group,deliberate:deliberate??null,writes,disabledIntermediate:true,destinationEnabled:true,focusRestored:!deliberate,deliberateFocusPreserved:!!deliberate,persisted};
   }catch(error){trace.error=String(error);trace.phase='failed';saveTrace();throw error;}
   finally{release();try{if(writes)await bounded(drained,'cleanup drain');}finally{await page.unroute(endpoint,handler);page.off('request',observe);trace.cleanup='released and unrouted';saveTrace();}}
  };
  for(let repeat=0;repeat<3;repeat++){commits.push(await heldCommit('ArrowDown','合成乙章',d));commits.push(await heldCommit('ArrowUp','合成甲章',a));}
  commits.push(await heldCommit('ArrowDown','合成乙章',d,'focus'));await reset();commits.push(await heldCommit('ArrowUp','合成甲章',a,'navigate'));await reset();assert.deepEqual(await order(),initial);
  // A real pointer drag on the newly clicked handle must still work after
  // cancelling another handle's keyboard preview, including cross-chapter drop.
  await preview('ArrowDown','合成乙章');await handle(other.id).scrollIntoViewIfNeeded();let r=await handle(other.id).boundingBox();await page.mouse.move(r.x+r.width/2,r.y+r.height/2);await page.mouse.down();await page.mouse.move(r.x+r.width/2+8,r.y+r.height/2,{steps:3});const target=page.locator(`[data-drop-id="${a1.id}"]`);await target.scrollIntoViewIfNeeded();r=await target.boundingBox();await page.mouse.move(r.x+r.width/2,r.y+r.height-2,{steps:10});await page.mouse.up();await page.locator('.p0-live').filter({hasText:'已移到 合成甲章，第 2 节'}).waitFor();await page.waitForFunction(id=>!document.querySelector(`[data-reorder-id="${id}"]`)?.disabled,other.id);const pointerOrder=await order();assert.deepEqual(pointerOrder,[{id:a,items:[a1.id,other.id,moving.id]},{id:d,items:[tail.id]}]);await reset();assert.deepEqual(await order(),pointerOrder);
  await page.evaluate(()=>document.fonts.ready);await page.screenshot({path:path.join(process.env.EVIDENCE_DIR,`b2-focus-complete-${width}-${theme}.png`),fullPage:true});
  records.push({width,theme,shortPresses,commits,crossChapterPointerAfterSwitch:true,pointerOrder});
  b=await api(page,'GET',`/books/${b.id}`);await api(page,'DELETE',`/books/${b.id}`,undefined,{'If-Match':`"${b.version}"`});const t=(await api(page,'GET','/trash/books?limit=100')).items.find(t=>t.id===b.id);await api(page,'DELETE',`/trash/books/${b.id}`,undefined,{'If-Match':`"${t.version}"`});
 }
 fs.writeFileSync(path.join(process.env.EVIDENCE_DIR,`b2-focus-${width}.json`),JSON.stringify(records,null,2));
};
