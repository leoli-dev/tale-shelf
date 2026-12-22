const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const drafts='v2-glass/supplemental-draft/';
const screens={
 'library-initial':drafts+'shelf.html','library-populated':drafts+'shelf.html','new-book':drafts+'new.html','no-results':drafts+'no-results.html',
 trash:drafts+'trash.html','trash-restore':drafts+'restore.html','trash-empty-initial':drafts+'empty-trash.html',
 edit:'text','edit-diff':'diff',history:'history','history-preview':'hprev','history-diff':'diff','restore-version':'restore',
 'reorder-412':'p0-rebuild/states.html','directory-412':'p0-rebuild/states.html',conflict:'p0-rebuild/states.html','delete-section':'p0-rebuild/states.html','delete-chapter':'p0-rebuild/states.html','trash-book':'p0-rebuild/states.html',
};
module.exports=async function reference(browser,page,name,theme,out,fallback,expectedDiff){
 let source=screens[name]??(/^b1-(edit|history)-.*-diff$/.test(name)?'diff':fallback);if(!source||['empty-book','book-menu','chapter-menu','section-menu','library-error','reader-error','book-loading'].includes(name))return null;
 if(source.endsWith('shelf.html')&&await page.locator('.library-empty').count())source=drafts+'empty.html';
 const bookReference=source==='p0-rebuild/book.html';
 if(bookReference)source='ui-reference/book.html?state='+((await page.locator('.book-reorder-bar').count())?'reorder':'browse')+'&clean=1';
 const referenceTheme=source.startsWith(drafts)?'dark':theme,comparisonLabel=`${referenceTheme}-reference/${theme}-actual`;
 const viewport=page.viewportSize(),context=await browser.newContext({viewport,deviceScaleFactor:2,colorScheme:theme});const ref=await context.newPage();
 try{const editor=!source.includes('/');if(editor)source=`editor-reference/prototype.html?s=${source}&theme=${theme}`;await ref.goto('http://references:8000/'+source);await ref.evaluate(theme=>{document.documentElement.dataset.theme=theme;},theme);await ref.evaluate(()=>document.fonts.ready);
 const raw=path.join(out,`${name}-${viewport.width}-${theme}-locked-reference.png`);await ref.screenshot({path:raw,fullPage:true});
 const banner=name.endsWith('-412');
 const rawFragment=banner?ref.locator('.p0-banner').first():editor&&source.includes('s=restore')?ref.locator('.dlg'):source==='p0-rebuild/states.html'?ref.locator(`.p0-dialog:has(#${{conflict:'d4','delete-section':'d1','delete-chapter':'d2','trash-book':'d3'}[name]})`):null;
 if(rawFragment&&await rawFragment.count())await rawFragment.screenshot({path:path.join(out,`${name}-${viewport.width}-${theme}-raw-dialog-reference.png`)});

 const rawToc=source==='p0-rebuild/section.html'?await ref.locator('.p0-toc a').evaluateAll(nodes=>nodes.map(n=>({text:n.textContent.trim(),top:n.getBoundingClientRect().top,height:n.getBoundingClientRect().height}))):[];
 // Keep the immutable source alongside the scoped comparison. P0 removes the
 // future audio/player/bookmark controls and uses the same immediate directory.
 const scoped=path.join(out,`${name}-${viewport.width}-${theme}-scoped-reference.png`);
 if(bookReference){
  const state=await page.evaluate(()=>({reorder:!!document.querySelector('.book-reorder-bar'),primary:document.querySelector('.p0-actions>.ts-primary')?.textContent,explanation:document.querySelector('.book-resume-explanation')?.textContent}));
  await ref.evaluate(({reorder,primary,explanation})=>{
   document.querySelector(reorder?'.ux-tree-browse':'.ux-tree-reorder')?.remove();
   document.querySelectorAll('.p0-astate').forEach(n=>{n.className='p0-astate';n.removeAttribute('aria-label');});document.querySelectorAll('.lifted,.drop-after').forEach(n=>n.classList.remove('lifted','drop-after'));document.querySelector('.p0-live')?.remove();
   const actions=document.querySelector('.p0-actions'),buttons=[...actions.children];
   if(primary){const n=buttons[0],icon=n.querySelector('.ui-icon');n.replaceChildren(...(icon?[icon]:[]),document.createTextNode(primary));}else buttons[0].remove();
   if(reorder)buttons[1].remove();else {const n=buttons[1],icon=n.querySelector('.ui-icon');n.replaceChildren(...(icon?[icon]:[]),document.createTextNode('批量生成'));}
   const more=buttons[2],icon=more.querySelector('.ui-icon');more.replaceChildren(...(icon?[icon]:[]),document.createTextNode('更多'));
   document.querySelector('.p0-bookhero .p0-help')?.remove();
   if(explanation){const p=document.createElement('p');p.className='book-resume-explanation';p.textContent=explanation;actions.append(p);}
  },state);
  await ref.addStyleTag({content:'.p0-actions{gap:10px}.book-resume-explanation{order:4;flex-basis:100%;min-width:0;overflow-wrap:anywhere;margin:-2px 0 0;font-size:12.5px;color:var(--muted)}'});
 }

 if(source==='p0-rebuild/section.html')await ref.evaluate(()=>{document.querySelectorAll('.p0-side,.p0-player,.p0-actions,.p0-banner').forEach(n=>n.remove());document.querySelectorAll('.p0-header button').forEach(n=>{if(!n.getAttribute('aria-label')?.startsWith('上一节')&&!n.getAttribute('aria-label')?.startsWith('下一节')&&!n.getAttribute('aria-label')?.startsWith('本节操作'))n.remove();});document.querySelectorAll('.p0-astate').forEach(n=>n.className='p0-astate');document.querySelector('.p0-meta span:last-child')?.remove();});
 if(source==='p0-rebuild/section.html')await ref.addStyleTag({content:'.p0-toc > li > a, .p0-toc ol a { min-height:44px; }'});
 const tocVariances=source==='p0-rebuild/section.html'?await ref.locator('.p0-toc a').evaluateAll((nodes,raw)=>nodes.map((n,i)=>({text:n.textContent.trim(),raw:raw[i],normalized:{top:n.getBoundingClientRect().top,height:n.getBoundingClientRect().height},cumulativeOffset:n.getBoundingClientRect().top-raw[i].top})),rawToc):[];
 const dialogId={conflict:'d4','delete-section':'d1','delete-chapter':'d2','trash-book':'d3'}[name];
 if(dialogId)await ref.evaluate(id=>{const dialog=document.querySelector(`.p0-dialog:has(#${id})`);document.querySelector('style')?.remove();document.body.replaceChildren(dialog);},dialogId);
 // Retain the previously approved FE-05p typography normalization as a
 // separately named derived reference, never as a replacement of the source.
 if(source.startsWith(drafts))await ref.addStyleTag({content:'h1{font-size:32px!important}h2{font-size:20px!important}.brand{font-size:20px!important}@media(max-width:767px){h1{font-size:26px!important}.brand{font-size:18px!important}.mobile .symbol{font-size:22px!important}}'});

 const editorGeometry=()=>[...document.querySelectorAll('.edhead h2,.dp,.prev h2,.head,.bar')].map(n=>{const r=n.getBoundingClientRect(),s=getComputedStyle(n),range=document.createRange();range.selectNodeContents(n);return{selector:n.className||n.tagName,text:n.textContent,x:r.x,y:r.y,width:r.width,height:r.height,fontSize:s.fontSize,lineHeight:s.lineHeight,lines:new Set([...range.getClientRects()].map(r=>Math.round(r.top*100)/100)).size};});
 const rawEditor=editor?await ref.evaluate(editorGeometry):[];
 const adaptations=bookReference?[{scope:'UX-03 locked browse/reorder reference replaces the superseded P0 action row; bind synthetic primary/explanation text, retain plan-mandated hidden batch/continuation in reorder, and place explanation in its full-width action-row line. All existing 2px action checks remain.'}]:[];
 if(bookReference){await ref.addStyleTag({content:'.p0-srow a{display:flex;align-items:center;min-width:44px;min-height:44px}.p0-empty a{display:inline-flex;align-items:center;min-width:44px;min-height:44px}.p0-sidebar a.p0-brand{min-width:44px;min-height:44px}'});adaptations.push({approval:'design-reference',scope:'existing book row anchors41.75→44, empty chapter add20→44, clickable brand40→44; no static branding made interactive'});}

 if(editor){
  await ref.addStyleTag({content: '@media(min-width:768px){.edhead h2{font-size:26px}}@media(max-width:767px){.prev h2{font-size:26px}.dp{font-size:17px;line-height:1.9}}'});
  const typographyOnly=path.join(out,`${name}-${viewport.width}-${theme}-typography-only-reference.png`);await ref.screenshot({path:typographyOnly,fullPage:true});const normalizedEditor=await ref.evaluate(editorGeometry);adaptations.push({kind:'scoped-typography-only',raw,derived:typographyOnly,rawMeasurements:rawEditor,normalizedMeasurements:normalizedEditor,offsets:normalizedEditor.map((n,i)=>({element:n.selector,y:n.y-rawEditor[i].y,height:n.height-rawEditor[i].height,lines:n.lines-rawEditor[i].lines}))});
  adaptations.push({approval:'design-reference',scope:'DESIGN-07 desktop editor/diff .edhead h2 24→26 and mobile history .prev h2 24→26 only'},{approval:'design-reference',scope:'DESIGN-07 mobile .dp 16.5→17, line-height 1.9 unchanged'});
  await ref.evaluate(()=>{document.querySelectorAll('.aside .eff li').forEach((n,i)=>{if(i>0)n.remove();});const seg=document.querySelector('.hl .top .seg');seg?.remove();const hint=document.querySelector('.hl .top p');if(hint)hint.style.marginTop='0';document.querySelectorAll('.dlg .chg li').forEach((n,i)=>{if(i>0)n.remove();});});
  adaptations.push({scope:'CORE-04 section-only revisions: omit future audio/bookmark/directory-draft consequences and chapter-history selector; no persistence claim'});
 }
 if(source==='p0-rebuild/section.html'){
  const historical=await page.locator('#historical-revision a').count()>0;
  await ref.addStyleTag({content: '.p0-sidebar.book>.p0-back{min-width:44px;min-height:44px;height:auto;margin-block:-6px}.p0-reading>.p0-crumb{display:flex;align-items:center;flex-wrap:wrap;gap:10px 8px;margin-top:-11.6px}.p0-reading>.p0-crumb a{display:inline-flex;align-items:center;min-width:44px;min-height:44px;overflow-wrap:anywhere;max-width:100%}.p0-reading>.p0-crumb+h1{margin-top:-3.6px}'});
  const typographyOnly=path.join(out,`${name}-${viewport.width}-${theme}-typography-only-reference.png`);await ref.screenshot({path:typographyOnly,fullPage:true});const normalizedEditor=await ref.evaluate(editorGeometry);adaptations.push({kind:'scoped-typography-only',raw,derived:typographyOnly,rawMeasurements:rawEditor,normalizedMeasurements:normalizedEditor,offsets:normalizedEditor.map((n,i)=>({element:n.selector,y:n.y-rawEditor[i].y,height:n.height-rawEditor[i].height,lines:n.lines-rawEditor[i].lines}))});
  adaptations.push({approval:'design-reference',scope:'reader back and breadcrumb minimum hit targets 44×44; preserve text anchors where non-overlapping'});
  if(historical){await ref.addStyleTag({content:'.p0-reading>.p0-banner>a{display:inline-flex;align-items:center;min-width:44px;min-height:44px}'});adaptations.push({approval:'design-reference',scope:'historical current-version anchor 21.59375→44 minimum height'});}
 }
 if(editor||bookReference)adaptations.push(await require('./core-04-reference-fixtures.cjs')(page,ref,name,expectedDiff));
 await ref.screenshot({path:scoped,fullPage:true});
 const measurements=[];
 if(banner){
  const actualBanner=page.locator('.book-page>.p0-banner').filter({hasText:'目录已在别处更新，已刷新为最新顺序。请重新操作一次。'}).first();
  const width=(await actualBanner.boundingBox()).width;
  await ref.evaluate(width=>{const node=document.querySelector('.p0-banner');document.body.replaceChildren(node);document.body.style.margin='0';node.style.width=width+'px';},width);
  await ref.screenshot({path:scoped,fullPage:true});
  const geometry=n=>{const r=n.getBoundingClientRect(),s=getComputedStyle(n),base=n.closest('.p0-banner').getBoundingClientRect();return{x:r.x-base.x,y:r.y-base.y,width:r.width,height:r.height,fontSize:parseFloat(s.fontSize),lineHeight:parseFloat(s.lineHeight)};};
  for(const [a,r]of [[':scope',':scope'],['.ui-icon','.ui-icon'],['.grow','.grow']]){const actual=await (a===':scope'?actualBanner:actualBanner.locator(a)).evaluate(geometry),locked=await(r===':scope'?ref.locator('.p0-banner'):ref.locator('.p0-banner').locator(r)).evaluate(geometry);const differences=Object.fromEntries(['x','y','width','height','fontSize','lineHeight'].map(k=>[k,actual[k]-locked[k]]));measurements.push({actualSelector:'.book-page>.p0-banner '+a,referenceSelector:'.p0-banner '+r,actual,locked,differences,scope:'state-matched banner fragment; same container width; within2 CSS px'});for(const[k,v]of Object.entries(differences))assert.ok(Math.abs(v)<=2,`${name} banner ${a} ${k}: ${v}`);}
  adaptations.push({scope:'DESIGN-08 states.html first 412 banner only; derived fragment uses actual container width; original gallery and raw fragment retained'});
 }

 async function inheritedHiddenHeading(selector){
  if(!editor||process.env.CORE04_BASELINE_REFERENCE_CONTINUATION!=='1'||!selector.includes('.section-workspace>header .sheet-heading')&&!selector.includes('.section-workspace>header .sheet-sub.book'))return false;
  return page.locator(selector).first().evaluate(n=>{const heading=n.closest('.sheet-heading');if(!heading)return false;const box=heading.getBoundingClientRect();return box.width===1&&box.height===1&&getComputedStyle(heading).clipPath==='inset(50%)';});
 }
 const anchorPairs=editor?[['.section-workspace>header','.head'],['.section-workspace>header .sheet-heading>h2','.head h1'],['.section-workspace>header .sheet-sub.book','.head .bk'],['.workspace-footer','.bar'],['.workspace-edit-head','.edhead'],['.workspace-edit-body textarea','.ta'],['.workspace-diff-head','.edhead'],['.workspace-diff-content>.diff-paragraph,.workspace-diff-content>.diff-fold>summary','.diff>.dp,.diff>.fold'],['.workspace-edit-notes','.aside'],['.history-list-pane','.hl'],['.history-preview h2','.prev h2'],['.workspace-buttons .ts-primary','.bar .btn.primary'],['.section-restore','.dlg'],['.section-restore .confirm-dialog-actions','.dlg .acts']]:bookReference?[['.p0-header','.p0-header'],['.p0-bookhero','.p0-bookhero'],['.p0-actions','.p0-actions'],['.p0-actions>.ts-button:first-child','.p0-actions>.ts-button:first-child'],['.p0-actions>.action-menu>button','.p0-actions>button:last-of-type'],['.p0-tree','.p0-tree'],['.p0-chapter','.p0-chapter']]:source==='p0-rebuild/section.html'?[['.section-header','.p0-header'],['.section-main>h1','.p0-reading>h1'],['.section-main>.p0-crumb','.p0-reading>.p0-crumb'],['.p0-body','.p0-body']]:source.startsWith(drafts)?[['.p0-header','header'],['.library-page>h1,.library-empty h1,.trash-page h1','main>h1'],['.library-card,.trash-card','.card'],['.trash-restore-actions','.card>.tools']]:[];
 for(const [actualSelector,referenceSelector] of anchorPairs){if(!await page.locator(actualSelector).count()||!await ref.locator(referenceSelector).count())continue;const measure=n=>{const r=n.getBoundingClientRect();return{x:r.x,y:r.y,width:r.width,height:r.height,text:(n.matches('input,textarea,select')?n.value:n.textContent)?.trim().slice(0,100)}};const actual=await page.locator(actualSelector).first().evaluate(measure),locked=await ref.locator(referenceSelector).first().evaluate(measure);measurements.push({actualSelector,referenceSelector,actual,locked,differences:Object.fromEntries(['x','y','width','height'].map(k=>[k,actual[k]-locked[k]])),scope:editor?'state-matched layout/action anchor; within2 CSS px':'layout/action anchor; shared shell/content offsets documented'});if(await inheritedHiddenHeading(actualSelector)){measurements.at(-1).scope='Exact layout-reference inherited UX-01 heading: intentionally screen-reader-only 1px clipped box, replaced visually by breadcrumbs; no matched visual-geometry claim. Stock assertions remain active without the explicit baseline continuation.';}else if(editor&&actual.width&&locked.width)for(const key of ['x','y','width','height'])assert.ok(Math.abs(actual[key]-locked[key])<=2,`${name} ${actualSelector} ${key}: ${actual[key]-locked[key]} px`);}

 if(source.startsWith(drafts)&&['library-populated','trash-restore'].includes(name)){
  const heading=measurements.find(m=>m.actualSelector.includes('library-page>h1')),header=measurements.find(m=>m.actualSelector==='.p0-header');
  assert.ok(heading&&header,`${name}: heading and header measured`);
  const residualY=heading.differences.y-header.differences.height;measurements.push({scope:'shared shell height separated from content heading residual',residualY,heading:heading.actualSelector,within2px:Math.abs(residualY)<=2});assert.ok(Math.abs(residualY)<=2,`${name}: content residual ${residualY}`);
 }
 if(['trash-empty-initial','trash'].includes(name)){
  const header=measurements.find(m=>m.actualSelector==='.p0-header'),shellHeightDelta=header.differences.height;
  const empty=name==='trash-empty-initial';
  const pairs=[['.trash-context','main>.context'],['.trash-heading h1','main>h1'],['.trash-card','.card'],...(empty?[['.trash-card>p','.card>p'],['.trash-empty-actions>a','.card>.tools>a']]:[['.trash-card>h2','.card>h2']])];
  for(const[actualSelector,referenceSelector]of pairs){
   const textOnly=false;
   const measure=(n,textOnly)=>{const box=n.getBoundingClientRect(),s=getComputedStyle(n),range=document.createRange();range.selectNodeContents(n);const r=textOnly?range.getBoundingClientRect():box;return{x:r.x,y:r.y,width:r.width,height:r.height,fontSize:parseFloat(s.fontSize),lineHeight:parseFloat(s.lineHeight),text:n.textContent.trim(),elementBox:{x:box.x,y:box.y,width:box.width,height:box.height}};};
   const actual=await page.locator(actualSelector).evaluate(measure,textOnly),locked=await ref.locator(referenceSelector).evaluate(measure,textOnly);
   const rawDifferences=Object.fromEntries(['x','y','width','height','fontSize','lineHeight'].map(k=>[k,actual[k]-locked[k]])),differences={...rawDifferences,y:rawDifferences.y-shellHeightDelta};
   const keys=!empty&&actualSelector==='.trash-card'?['x','y','width','fontSize','lineHeight']:!empty&&actualSelector==='.trash-heading h1'?['x','y','height','fontSize','lineHeight']:Object.keys(differences);
   measurements.push({actualSelector,referenceSelector,actual,locked,rawDifferences,differences:Object.fromEntries(keys.map(k=>[k,differences[k]])),shellHeightDelta,scope:'state-matched trash anchor after documented shared shell height; within2 CSS px',context:!empty?'Mandatory clear/purge actions absent from legacy example; clear action consumes heading width and purge changes card height, recorded in rawDifferences rather than claimed equivalent.':undefined});
   for(const key of keys)assert.ok(Math.abs(differences[key])<=2,`${name} ${actualSelector} ${key}: ${differences[key]}`);
   if(empty&&actualSelector!=='.trash-card')assert.equal(actual.text,locked.text);
  }
 }
 for(const [actualSelector,referenceSelector,keys]of [['.p0-actions','.p0-actions',['width','height']],['.p0-actions>.ts-button:first-child','.p0-actions>.ts-button:first-child',['width','height']],['.p0-actions>.action-menu>button','.p0-actions>button:last-of-type',['width','height']],['.p0-bookhero .book-cover','.p0-bookhero img',['width','height']],['.p0-srow .p0-handle','.p0-srow .p0-handle',['width','height']],['.p0-chapter .p0-handle','.p0-chapter .p0-handle',['width','height']],['.section-workspace>header .sheet-heading>h2','.head h1',['fontSize','lineHeight']],['.section-workspace>header .sheet-sub.book','.head .bk',['fontSize','lineHeight']],['.p0-body','.p0-body',['fontSize','lineHeight']],['.section-main>h1','.p0-reading h1',['fontSize','lineHeight']]]){
 if(!await page.locator(actualSelector).count()||!await ref.locator(referenceSelector).count())continue;
 const measure=locator=>locator.first().evaluate(n=>{const r=n.getBoundingClientRect(),s=getComputedStyle(n);return{width:r.width,height:r.height,fontSize:parseFloat(s.fontSize),lineHeight:parseFloat(s.lineHeight)};});
 const actual=await measure(page.locator(actualSelector)),locked=await measure(ref.locator(referenceSelector));const inheritedHidden=await inheritedHiddenHeading(actualSelector);if(!inheritedHidden&&(actualSelector.startsWith('.p0-actions')||actualSelector.includes('sheet-heading')||actualSelector.includes('sheet-sub.book')))for(const key of keys)assert.ok(Math.abs(actual[key]-locked[key])<=2,`${name} ${actualSelector} ${key}: ${actual[key]-locked[key]}`);measurements.push({actualSelector,referenceSelector,actual,locked,differences:Object.fromEntries(keys.map(k=>[k,Math.abs(actual[k]-locked[k])])),within2px:!inheritedHidden&&keys.every(k=>Math.abs(actual[k]-locked[k])<=2),...(inheritedHidden?{scope:'Exact layout-reference inherited UX-01 screen-reader-only heading; font metrics are not a matched visual fixture'}:{})});
 }
 const variances=source==='p0-rebuild/section.html'?[{id:'reader-toc-44px',approval:'design-reference',scope:'reader TOC chapter and section links only',chapterMinimum:{raw:40,normalized:44},sectionMinimum:{raw:34,normalized:44},rows:tocVariances}]:[];
 fs.writeFileSync(path.join(out,`${name}-${viewport.width}-${theme}-reference-controls.json`),JSON.stringify({source,referenceTheme,actualTheme:theme,comparisonLabel,raw,scoped,measurements,variances,adaptations},null,2));
 const selector=banner?'.p0-banner':name==='restore-version'?'.dlg':name==='new-book'?'.card':dialogId?'.p0-dialog':null;const actualSelector=banner?'.book-page>.p0-banner':name==='restore-version'?'.section-restore':name==='new-book'?'.library-form':dialogId?'dialog[open]:not(.section-workspace)':null;
 const comparison=selector?path.join(out,`${name}-${viewport.width}-${theme}-dialog-reference.png`):scoped;if(selector)await ref.locator(selector).screenshot({path:comparison});
 return{raw,scoped:comparison,source,referenceTheme,comparisonLabel,actualSelector,variances:[...variances,...adaptations]};
 }finally{await context.close();}
};
