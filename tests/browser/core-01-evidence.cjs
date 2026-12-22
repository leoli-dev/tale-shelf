const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const {compare}=require('./design-compare.cjs');
const out=process.env.EVIDENCE_DIR;
const referenceRoot='http://references:8000';
const fontRuling=`h1{font-size:32px!important}h2{font-size:20px!important}.brand{font-size:20px!important}@media(max-width:767px){h1{font-size:26px!important}.brand{font-size:18px!important}.mobile .symbol{font-size:22px!important}}`;
function rgb(text){return text.match(/[\d.]+/g).slice(0,3).map(Number);}
function luminance(values){return values.map(v=>v/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4).reduce((n,v,i)=>n+v*[.2126,.7152,.0722][i],0);}
function ratio(a,b){const values=[luminance(rgb(a)),luminance(rgb(b))].sort((a,b)=>b-a);return(values[0]+.05)/(values[1]+.05);}
class Evidence{
 constructor(browser){this.browser=browser;this.pairs=[];this.geometry=[];this.layout=[];this.contrast=[];this.textContrast=[];this.errors=[];this.expectedHttp=[];this.expectedFailures=[];this.observed=new WeakSet();this.observedPages=0;this.pendingConsole=[];}
 expectHttp(url,status,method='GET'){this.expectedFailures.push({url,status,method});}
 observe(page){
  if(this.observed.has(page))return;this.observed.add(page);this.observedPages++;
  const progress404=new Map(),methods=new Map(),httpErrors=[],progressPath=/\/api\/v1\/(?:books\/[^/?]+\/(?:reading-progress|listening)|playback\/progress)(?:[?#]|$)/;
  page.on('request',request=>methods.set(request.url(),request.method()));
  page.on('response',response=>{if(response.status()>=400){httpErrors.push({url:response.url(),method:response.request().method(),status:response.status()});fs.writeFileSync(path.join(out,'http-errors.json'),JSON.stringify(httpErrors,null,2));}});
  page.on('response',response=>{if(response.status()===404&&progressPath.test(response.url())){const queue=progress404.get(response.url())??[];queue.push(response.request().method());progress404.set(response.url(),queue);}});
  page.on('pageerror',error=>this.errors.push(error.message));
  page.on('console',msg=>{if(msg.type()!=='error')return;this.pendingConsole.push(new Promise(resolve=>setTimeout(()=>{
   const text=msg.text(),url=msg.location().url;
   const absent=/Failed to load resource.*404/.test(text)&&progressPath.test(url)&&(progress404.get(url)?.shift()==='GET'||methods.get(url)==='GET');
   const declared=/Failed to load resource/.test(text)&&this.expectedFailures.some(expected=>expected.url===url&&text.includes('status of '+expected.status+' ')&&httpErrors.some(actual=>actual.url===url&&actual.method===expected.method&&actual.status===expected.status));
   if(absent||declared||/Failed to load resource.*(?:401|403|409|412|422|429|503)/.test(text))this.expectedHttp.push(text);else this.errors.push(text+' @ '+url);
   resolve();
  },0)));});
 }

 async matrix(page,state){
  const original=page.viewportSize();
  for(const theme of ['dark','light'])for(const width of [320,390,768,1440]){
   await page.emulateMedia({colorScheme:theme});await page.setViewportSize({width,height:width===390?844:900});
   await page.waitForFunction(theme=>document.documentElement.dataset.theme===theme,theme);
   const result=await page.evaluate(()=>{const dialog=[...document.querySelectorAll('dialog[open]')].at(-1);const container=dialog??document.body;const nodes=[...container.querySelectorAll('input,button,[role=radio],a[href],h1,h2,label')].filter(n=>n.getClientRects().length&&getComputedStyle(n).visibility!=='hidden');const outside=nodes.filter(n=>{const r=n.getBoundingClientRect();if(r.left>=-.5&&r.right<=innerWidth+.5)return false;const scroll=n.closest("[role=region][tabindex=\"0\"][aria-label]");if(scroll){const box=scroll.getBoundingClientRect();return box.left<-.5||box.right>innerWidth+.5||getComputedStyle(scroll).overflowX!=="auto";}return true;}).map(n=>n.tagName);return{document:document.documentElement.scrollWidth<=innerWidth,container:container.scrollWidth<=container.clientWidth+1,outside};});
   assert.ok(result.document&&result.container&&result.outside.length===0,`${state} ${theme}/${width}: ${JSON.stringify(result)}`);this.layout.push({state,theme,width,...result});
   const contrast=await page.evaluate(()=>{
    const canvas=document.createElement('canvas');canvas.width=canvas.height=1;const ctx=canvas.getContext('2d');
    const rgba=color=>{ctx.clearRect(0,0,1,1);ctx.fillStyle=color;ctx.fillRect(0,0,1,1);const p=[...ctx.getImageData(0,0,1,1).data];return[p[0],p[1],p[2],p[3]/255];};
    const over=(a,b)=>{const alpha=a[3]+b[3]*(1-a[3]);return [...a.slice(0,3).map((v,i)=>(v*a[3]+b[i]*b[3]*(1-a[3]))/alpha),alpha];};
    const luminance=c=>c.slice(0,3).map(v=>v/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4).reduce((n,v,i)=>n+v*[.2126,.7152,.0722][i],0);
    const allowed=[11.5,12,12.5,13,13.5,14,14.5,15,16,17,17.5,18,19,20,22,26,30,32];let minimum=100,checked=0,excluded=0;const invalidSizes=[];
    for(const node of document.querySelectorAll('body *')){
     if(!node.getClientRects().length||!([...node.childNodes].some(n=>n.nodeType===3&&n.textContent.trim())||node.matches('input')))continue;
     if(node.closest('button:disabled,input:disabled,select:disabled,textarea:disabled,[aria-disabled="true"]')){excluded++;continue;}
     const style=getComputedStyle(node);if(style.visibility==='hidden')continue;
     const chain=[];for(let n=node;n;n=n.parentElement)chain.push(n);
     let bg=[255,255,255,1];for(const n of chain.reverse())bg=over(rgba(getComputedStyle(n).backgroundColor),bg);
     const fg=over(rgba(style.color),bg);const values=[luminance(fg),luminance(bg)].sort((a,b)=>b-a);const ratio=(values[0]+.05)/(values[1]+.05);minimum=Math.min(minimum,ratio);checked++;
     if(!allowed.includes(parseFloat(style.fontSize)))invalidSizes.push(style.fontSize);
    }
    return{minimum,checked,excluded,invalidSizes};
   });
   assert.ok(contrast.minimum>=4.5,`${state} ${theme}/${width}: text contrast ${contrast.minimum}`);assert.deepEqual(contrast.invalidSizes,[],`${state}: rendered font sizes`);this.textContrast.push({state,theme,width,...contrast});
  }
  await page.setViewportSize(original);await page.emulateMedia({colorScheme:'dark'});
 }
 async shot(page,name,{reference,actualSelector,referenceSelector,referenceState,measure=[]}={}){
  await page.evaluate(()=>document.fonts.ready);
  await page.screenshot({path:path.join(out,name+'-full.png'),fullPage:true});
  const actual=actualSelector?page.locator(actualSelector):page;
  const actualPath=path.join(out,name+'-actual.png');await actual.screenshot({path:actualPath,...(actualSelector?{}:{fullPage:true})});
  if(!reference)return;
  const viewport=page.viewportSize();const context=await this.browser.newContext({viewport,deviceScaleFactor:2,colorScheme:'dark'});const ref=await context.newPage();
  await ref.goto(referenceRoot+'/'+reference);await ref.evaluate(()=>document.fonts.ready);
  if(reference.includes('supplemental-draft'))await ref.addStyleTag({content:fontRuling});
  if(referenceState==='list'||referenceState==='admin-shell')await ref.locator('.p0-dialog,.p0-scrim').evaluateAll(nodes=>nodes.forEach(n=>n.remove()));
  if(referenceState==='admin-shell')await ref.evaluate(()=>{
   // CORE-01 stages only Users; retain the approved admin-shell geometry.
   const nav=document.querySelector('.p0-sidebar .p0-nav');const links=[...nav.querySelectorAll('a')];links.slice(1).forEach(n=>n.remove());links[0].setAttribute('aria-current','page');
   document.querySelector('.p0-header h1').textContent='用户';const button=document.querySelector('.p0-header button');button.replaceChildren(button.querySelector('.ui-icon'),document.createTextNode('\u00a0新建用户'));
  });
  if(referenceSelector?.startsWith('.p0-dialog:has(#d1)')){
   // states.html explicitly overrides dialog positioning for its gallery.
   // Remove that presentation scaffold to capture the same real dialog state.
   await ref.evaluate(()=>{const dialog=document.querySelector('.p0-dialog:has(#d1)');document.querySelector('style')?.remove();document.body.replaceChildren(dialog);});
   await ref.getByRole('button',{name:'取消',exact:true}).focus();await ref.keyboard.press('Tab');await ref.keyboard.press('Shift+Tab');
  }
  if(actualSelector?.includes('.p0-banner')){
   const text=await page.locator(actualSelector).innerText();const width=await page.locator(actualSelector).evaluate(node=>node.getBoundingClientRect().width);
   await ref.locator(referenceSelector).evaluate((node,{text,width})=>{node.querySelector('.grow').textContent=text;node.style.width=width+'px';},{text,width});
  }
  const source=referenceSelector?ref.locator(referenceSelector):ref;
  const referencePath=path.join(out,name+'-reference.png');await source.screenshot({path:referencePath,...(referenceSelector?{}:{fullPage:true})});
  const approvedReference=reference.startsWith('p0-rebuild/')?`/design/p0-rebuild/png/${reference.split('/').pop().replace('.html','')}-${viewport.width}.png`:referenceRoot+'/'+reference;
  const design=reference==='p0-rebuild/providers.html'&&!referenceState&&!actualSelector?approvedReference:referencePath;
  this.pairs.push({name,design,actual:actualPath,viewport,scoped:!!actualSelector,approvedReference,referenceHtml:reference,derivedReference:referencePath,referenceState:referenceState??'matching open/default state'});
  for(const item of measure){
   const get=async(loc,relativeTo)=>loc.evaluate((node,relativeTo)=>{const r=node.getBoundingClientRect(),s=getComputedStyle(node),origin=relativeTo?document.querySelector(relativeTo).getBoundingClientRect():{x:0,y:0};return{x:r.x-origin.x,y:r.y-origin.y,width:r.width,height:r.height,padding:s.padding,borderRadius:s.borderRadius,fontSize:s.fontSize,lineHeight:s.lineHeight,gap:s.gap,marginTop:s.marginTop,marginBottom:s.marginBottom};},relativeTo);
   const a=await get(page.locator(item.actual),item.relativeTo?.actual),b=await get(ref.locator(item.reference),item.relativeTo?.reference);
   const differences=Object.fromEntries([...(item.dimensions??['width','height']),...(item.position?['x','y']:[])].map(k=>[k,Math.abs(a[k]-b[k])]));
   let headerRelative;
   if(item.belowHeader){const actualHeader=await page.locator('.p0-header').boundingBox(),referenceHeader=await ref.locator('.p0-header').boundingBox();headerRelative={rawYDifference:a.y-b.y,actualHeader,referenceHeader,actualGap:a.y-actualHeader.y-actualHeader.height,referenceGap:b.y-referenceHeader.y-referenceHeader.height};differences.y=Math.abs(headerRelative.actualGap-headerRelative.referenceGap);}
   this.geometry.push({state:name,element:item.actual,actual:a,reference:b,differences,headerRelative,rule:item.rule??'within 2 CSS px'});
   if(!item.documentOnly)for(const [key,value]of Object.entries(differences))assert.ok(value<=2,`${name} ${item.actual} ${key} differs ${value}px`);
   if(item.styles)for(const key of item.styles)assert.equal(a[key],b[key],`${name} ${item.actual}: ${key}`);
  }
  await context.close();
 }
 async buttonContrast(page,selector){const button=page.locator(selector);for(const theme of ['dark','light']){await page.emulateMedia({colorScheme:theme});for(const state of ['rest','hover','focus']){await page.mouse.move(0,0);if(state==='hover')await button.hover();if(state==='focus')await button.focus();const colors=await button.evaluate(node=>{const s=getComputedStyle(node);return{color:s.color,background:s.backgroundColor,radius:s.borderRadius,outline:s.outlineStyle,fontWeight:s.fontWeight,borderTop:s.borderTopWidth,borderLeft:s.borderLeftWidth};});const value=ratio(colors.color,colors.background);assert.ok(value>=4.5,`${selector} ${theme}/${state} contrast ${value}`);if(selector.includes('danger')){assert.equal(colors.radius,'999px');assert.equal(colors.fontWeight,'600');assert.equal(colors.borderLeft,'0px');assert.equal(colors.borderTop,page.viewportSize().width>=768?'1px':'0px');}this.contrast.push({selector,theme,state,ratio:value,...colors});}}await page.emulateMedia({colorScheme:'dark'});}
 async finish(){await Promise.all(this.pendingConsole);await compare(this.browser,this.pairs);assert.deepEqual(this.errors,[]);fs.writeFileSync(path.join(out,'manifest.json'),JSON.stringify(this.pairs,null,2));fs.writeFileSync(path.join(out,'results.json'),JSON.stringify({browser:'Thorium M138',dpr:2,observedPages:this.observedPages,layout:this.layout,geometry:this.geometry,contrast:this.contrast,textContrast:this.textContrast,consoleErrors:this.errors,expectedHttpErrors:this.expectedHttp,comparisons:this.pairs.map(p=>p.name)},null,2));}
}
module.exports={Evidence};
