const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
module.exports=async({browser,page,name,reference,theme,actual,out,pairs})=>{
 const viewport=page.viewportSize(),prefix=`${name}-${viewport.width}-${theme}`;
 const metadata={actualTheme:theme,theme,viewport,comparisonKind:'contextual',geometryClaim:false};
 if(name==='reader-settings'){
  const file=`reader-settings-${viewport.width}-${theme}-normal.png`,source=path.join('/aa-reference',file),raw=path.join(out,prefix+'-raw-reference.png');
  fs.copyFileSync(source,raw);const sha256=crypto.createHash('sha256').update(fs.readFileSync(source)).digest('hex'),locked=require('./core-05-aa-references.json').files[file];assert.equal(sha256,locked.sha256,'Aa source must match the recorded accepted screenshot');
  pairs.push({name:prefix,design:raw,actual,...metadata,referenceTheme:theme,source:path.join(process.env.AA_REFERENCE_SOURCE,file),sourceSha256:sha256,variances:'Exact accepted Aa screenshot; context contains legacy audio/pagination. Added font/width controls and omitted pagination change dialog height.'});
  const ref=await browser.newPage({viewport,deviceScaleFactor:2});await ref.setContent('<body style="margin:0"><img id="source"></body>');await ref.locator('img').evaluate((img,{url,width})=>{img.src=url;img.style.width=width+'px';}, {url:'data:image/png;base64,'+fs.readFileSync(source).toString('base64'),width:viewport.width});await ref.locator('img').evaluate(img=>img.decode());
  // Recorded rectangles in these exact accepted screenshot files, in CSS pixels.
  const clip=locked.dialog;
  const scoped=path.join(out,prefix+'-dialog-reference.png'),live=path.join(out,prefix+'-dialog-actual.png');await ref.screenshot({path:scoped,clip});await page.getByRole('dialog').screenshot({path:live});await ref.close();
  pairs.push({name:prefix+'-dialog',design:scoped,actual:live,...metadata,comparisonKind:'scoped',scoped:true,scope:'Aa dialog/sheet only; explicit plan-driven control and height differences, no global pixel-equivalence claim',referenceTheme:theme,sourceSha256:sha256,referenceClip:clip});return;
 }
 if(!reference)return;
 const ref=await browser.newPage({viewport,deviceScaleFactor:2,colorScheme:theme});await ref.goto('http://references:8000/'+reference);await ref.evaluate(()=>document.fonts.ready);if(reference.startsWith('p0-rebuild/'))await ref.evaluate(t=>document.documentElement.dataset.theme=t,theme);
 const raw=path.join(out,prefix+'-raw-reference.png');await ref.screenshot({path:raw,fullPage:true});const referenceTheme=reference.startsWith('v2-glass/supplemental')?'dark':theme;
 pairs.push({name:prefix,design:raw,actual,...metadata,referenceTheme,source:reference,variances:name==='continued-reader'?'Functional restored-scroll evidence only; unscrolled prototype is contextual.':name==='anchor'?'Plan uses section reader; standalone anchor draft is contextual.':'Raw contextual comparison; plan-required controls, shared shell and tokens differ.'});
 if(name==='empty-bookmarks'){
  const rawMain=await ref.locator('main').boundingBox(),actualMain=await page.locator('.p0-main').boundingBox();
  await ref.addStyleTag({content:`h1{font-size:${viewport.width===390?26:32}px}header{height:${actualMain.y}px}`});
  const rows=[];for(const [label,live,design]of [['context','.bookmarks-empty>.context','main>.context'],['heading','.bookmarks-empty>h1','main>h1'],['card','.bookmarks-empty>.bookmarks-card','main>.card'],['copy','.bookmarks-empty .bookmarks-card>p','main>.card>p'],['CTA','.bookmarks-empty-actions .ts-button','main>.card .btn']]){
   const measure=(locator,main)=>locator.evaluate((n,main)=>{const r=n.getBoundingClientRect();return{x:r.x-main.x,y:r.y-main.y,width:r.width,height:r.height,viewportY:r.y,radius:getComputedStyle(n).borderRadius};},main);
   const a=await measure(page.locator(live),actualMain),r=await measure(ref.locator(design),await ref.locator('main').boundingBox());const differences=Object.fromEntries(['x','y','width','height'].map(k=>[k,Math.abs(a[k]-r[k])]));rows.push({label,actual:a,reference:r,differences});for(const[k,d]of Object.entries(differences))assert.ok(d<=2.0001,`empty ${viewport.width} ${label} ${k}: ${d}`);
  }
  const derived=path.join(out,prefix+'-derived-reference.png'),scoped=path.join(out,prefix+'-content-actual.png');await ref.locator('main').screenshot({path:derived});await page.locator('.p0-main').screenshot({path:scoped});
  const ruling={approval:'design-reference',shellOffset:actualMain.y-rawMain.y,fontSubstitutions:viewport.width===390?'28 → 26px':'34 → 32px',localCTARadius:'9px',relativeTo:'main',rows};fs.writeFileSync(path.join(out,prefix+'-geometry.json'),JSON.stringify(ruling,null,2));
  pairs.push({name:prefix+'-content',design:derived,actual:scoped,...metadata,comparisonKind:'scoped-derived',scoped:true,geometryClaim:'content anchors within 2 CSS px relative to main',referenceTheme,...ruling});
 }
 if(name==='old-bookmark'){
  const design=path.join(out,prefix+'-warning-reference.png'),live=path.join(out,prefix+'-warning-actual.png');await ref.locator('.p0-banner.warn').screenshot({path:design});await page.locator('#bookmark-revision').screenshot({path:live});pairs.push({name:prefix+'-warning',design,actual:live,...metadata,comparisonKind:'scoped',scoped:true,referenceTheme,scope:'Warning only; raw prototype width retained; surrounding audio/reader is contextual'});
 }
 await ref.close();
};
