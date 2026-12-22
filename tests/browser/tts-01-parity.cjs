const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const metrics=(page,selector,relative)=>page.locator(selector).first().evaluate((n,relative)=>{const r=n.getBoundingClientRect(),p=relative?document.querySelector(relative).getBoundingClientRect():{x:0,y:0},s=getComputedStyle(n);return{x:r.x-p.x,y:r.y-p.y,width:r.width,height:r.height,fontSize:s.fontSize,lineHeight:s.lineHeight,padding:s.padding,borderRadius:s.borderRadius,gap:s.gap};},relative);
module.exports=async({browser,page,evidence,out,width,checks,kind})=>{
 const context=await browser.newContext({viewport:page.viewportSize(),deviceScaleFactor:2,colorScheme:'dark'}),ref=await context.newPage();
 const form=['add','model','manual'].includes(kind);
 await page.evaluate(()=>scrollTo(0,0));await ref.goto(`http://references:8000/p0-rebuild/${kind==='list'||form?'providers':'provider'}.html`);await ref.evaluate(()=>document.fonts.ready);
 const raw=path.join(out,`parity-${kind}-${width}-raw.png`);await ref.screenshot({path:raw,fullPage:true});
 const rawHeadings=!form&&kind!=='list'?await Promise.all([2].map(n=>metrics(ref,`.p0-card:nth-of-type(${n}) h2`))):null;
 if(form){
  const primary=await page.locator('dialog[open] .ts-primary').innerText();await ref.locator('.p0-dialog .ts-primary').evaluate((n,text)=>n.textContent=text,primary);
 }else if(kind==='list'){
  const content=await page.locator('.providers .p0-prow').first().innerHTML();await ref.evaluate(content=>{document.querySelectorAll('.p0-dialog,.p0-scrim').forEach(n=>n.remove());const rows=[...document.querySelectorAll('.p0-prow')];rows[0].innerHTML=content;rows.slice(1).forEach(n=>n.remove());},content);
 }else{
  await ref.addStyleTag({content:'.p0-card:nth-of-type(2) h2,.p0-card:nth-of-type(3) h2{font-size:22px}'});
  for(const n of [2,3]){const text=await page.locator(`.provider-detail > .p0-card:nth-of-type(${n}) .provider-card-heading p`).innerText();await ref.locator(`.p0-main > .p0-card:nth-of-type(${n}) p`).first().evaluate((node,text)=>node.textContent=text,text);}
  // Same row content/count/default options; retain the locked table/control CSS.
  const table=await page.locator('.provider-models').innerHTML();await ref.locator('.p0-card:nth-of-type(2) .p0-table').evaluate((n,html)=>n.innerHTML=html,table);
  await ref.addStyleTag({content:'.p0-card:nth-of-type(2) select{height:40px}.provider-mobile-options{display:none;font-size:12px}.provider-edit{font:inherit;color:var(--accent-soft);padding:0;border:0;background:transparent}@media(max-width:767px){.provider-mobile-options{display:block}}'});
 }
 const records=[];
 async function match(name,a,b,props=['width','height'],relativeA,relativeB,styles=[]){const actual=await metrics(page,a,relativeA),reference=await metrics(ref,b,relativeB),differences=Object.fromEntries(props.map(k=>[k,Math.abs(actual[k]-reference[k])]));fs.writeFileSync(path.join(out,`parity-${kind}-${width}-${name.replace(/[^a-z0-9]+/gi,'-')}-measurement.json`),JSON.stringify({actual,reference,differences},null,2));for(const[k,v]of Object.entries(differences))assert.ok(v<=2,`${kind}/${width}/${name}/${k}: ${v}`);for(const k of styles)assert.equal(actual[k],reference[k],`${name} ${k}`);const record={state:`parity-${kind}-${width}`,element:name,actual,reference,differences,rule:'matched content; 2 CSS px; only nested headings derived 22.5→22'};records.push(record);evidence.geometry.push(record);}
 if(form){
  await match('standard sheet','dialog[open]','.p0-dialog',['width'],undefined,undefined,['padding','borderRadius']);
  await match('sheet heading','dialog[open] h2','.p0-dialog h2',['height'],undefined,undefined,['fontSize','lineHeight']);
  await match('sheet close','dialog[open] header .ts-icon','.p0-dialog header .ts-icon',['width','height']);
  await match('sheet field','dialog[open] .p0-input','.p0-dialog .p0-input',['width','height'],undefined,undefined,['fontSize','padding','borderRadius']);
  await match('sheet primary matched label','dialog[open] .ts-primary','.p0-dialog .ts-primary',['width','height'],undefined,undefined,['fontSize','borderRadius']);
  await evidence.buttonContrast(page,'dialog[open] .ts-primary');
 }else if(kind==='list'){
  await match('provider row','.providers .p0-prow','.p0-prow',['width','height','x','y'],undefined,undefined,['padding','gap','borderRadius']);
  await match('provider kind anchor','.providers .kind','.p0-prow .kind',['width','height','x','y']);
  await match('provider label anchor','.providers .grow b','.p0-prow .grow b',['height','x','y'],undefined,undefined,['fontSize']);
 }else{
  const hierarchy=page.locator('.p0-header .crumbs-overflow');
  const collapsed=await hierarchy.isVisible();
  if(collapsed)await hierarchy.locator('summary').click();
  const ancestor=page.locator('.p0-header a[href="/admin/providers"]:visible').first();
  assert.equal(await ancestor.getAttribute('href'),'/admin/providers');
  await ancestor.focus();
  const target=await ancestor.evaluate(n=>{const r=n.getBoundingClientRect();return{width:r.width,height:r.height,hit:n.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)),focused:n===document.activeElement};});
  assert.ok(target.width>=44&&target.height>=(collapsed?44:36)&&target.hit&&target.focused,JSON.stringify(target));
  records.push({state:`parity-${kind}-${width}`,element:'UX-01 provider ancestor replaces old back button',actual:target,rule:'reachable ancestor target; header navigation compared by UX-01 suite'});
  if(collapsed)await page.keyboard.press('Escape');
  for(const n of [2]){const a=`.provider-detail > .p0-card:nth-of-type(${n})`,b=`.p0-main > .p0-card:nth-of-type(${n})`;await match(`card ${n} heading`,`${a} h2`,`${b} h2`,['height','x','y'],a,b,['fontSize','lineHeight']);await match(`card ${n} subtitle`,`${a} .provider-card-heading p`,`${b} p`,['height','x','y'],a,b,['fontSize','lineHeight']);}
  await match('native default select equivalent table','.provider-models select','.p0-card:nth-of-type(2) select',['width','height'],undefined,undefined,['fontSize','padding','borderRadius']);
  // UX-06 replaces the voice card; its independent locked UX-FIX comparison
  // lives in ux-06-voice-language.cjs. Keep P0 model assertions here.
  const derived=await Promise.all([2].map(n=>metrics(ref,`.p0-card:nth-of-type(${n}) h2`))),actual=await Promise.all([2].map(n=>metrics(page,`.provider-detail > .p0-card:nth-of-type(${n}) h2`)));fs.writeFileSync(path.join(out,`parity-${kind}-${width}-font-substitution.json`),JSON.stringify({rule:'Only locked model/voice headings 22.5→22px; raw preserved',raw:rawHeadings,derived,actual,effects:derived.map((v,i)=>({fontSize:parseFloat(v.fontSize)-parseFloat(rawHeadings[i].fontSize),height:v.height-rawHeadings[i].height,lineHeight:parseFloat(v.lineHeight)-parseFloat(rawHeadings[i].lineHeight)}))},null,2));
  if(kind==='voices')await match('manual voice deletion control','.provider-voices .p0-small','.p0-card:nth-of-type(3) .p0-small',['width','height'],undefined,undefined,['fontSize','padding','borderRadius']);
 }
 const actual=path.join(out,`parity-${kind}-${width}-actual.png`),design=path.join(out,`parity-${kind}-${width}-derived.png`);await page.screenshot({path:actual,fullPage:true});await ref.screenshot({path:design,fullPage:true});evidence.pairs.push({name:`parity-${kind}-${width}-matched`,actual,design,viewport:page.viewportSize(),caption:form?'Contextual standard Sheet; primary label matched for control geometry; approved fields differ':kind==='list'?'Derived matched list: modal removed; same fake row content':'P0 model controls: nested heading 22.5→22; voice card superseded by locked UX-06 and verified separately',rawReference:raw,referenceKind:form?'contextual standard sheet with matched controls':'derived matched-state',derivedChanges:form?['primary label matched']:kind==='list'?['remove modal/scrim','equivalent fake row']:['nested heading 22.5→22','equivalent subtitles; omit deferred preview sentence','equivalent table rows; approved mobile parameter annotation'],measurements:records});
 if(kind==='detail'){
  const targetRecords=[];const original=page.viewportSize();
  for(const w of [320,390,768,1440]){await page.setViewportSize({width:w,height:w===390?844:900});await page.evaluate(()=>scrollTo(0,0));const overlaps=await page.evaluate(()=>{const nodes=[...document.querySelectorAll('.provider-detail button,.provider-detail input,.provider-detail select,.provider-detail a[href],.p0-header a[href],.p0-header button')].filter(n=>n.getClientRects().length&&!n.matches(':disabled'));const rects=nodes.map(n=>n.getBoundingClientRect());const result=[];for(let a=0;a<rects.length;a++)for(let b=a+1;b<rects.length;b++){const x=Math.min(rects[a].right,rects[b].right)-Math.max(rects[a].left,rects[b].left),y=Math.min(rects[a].bottom,rects[b].bottom)-Math.max(rects[a].top,rects[b].top);if(x>.5&&y>.5)result.push([a,b,x,y]);}return result;});assert.deepEqual(overlaps,[],`overlapping targets at ${w}`);const controls=page.locator('.provider-detail button,.provider-detail input,.provider-detail select,.provider-detail a[href],.p0-header a[href],.p0-header button');let checked=0;for(const node of await controls.elementHandles()){if(!await node.isVisible())continue;if(await node.isDisabled()){assert.ok(await node.evaluate(n=>!!n.closest('[title]')),'disabled control needs explanation');continue;}await node.scrollIntoViewIfNeeded();const hit=await node.evaluate(n=>{const r=n.getBoundingClientRect(),x=(r.left+r.right)/2,y=(r.top+r.bottom)/2;const top=document.elementFromPoint(x,y);return{x,y,width:r.width,height:r.height,hit:top===n||n.contains(top)};});assert.ok(hit.hit,`unreachable control at ${w}: ${await node.getAttribute('aria-label')}`);checked++;}assert.ok(checked>5);targetRecords.push({width:w,checked,reachable:true,overlaps:[]});}
  await page.setViewportSize(original);await page.evaluate(()=>scrollTo(0,0));await evidence.buttonContrast(page,'.provider-actions .ts-primary');fs.writeFileSync(path.join(out,`target-coverage-${width}.json`),JSON.stringify(targetRecords,null,2));checks.push(`nonempty reachable target coverage at four widths (detail ${width})`);
 }
 await context.close();
};
