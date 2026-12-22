const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');

async function focusBounds(page,node,label){
 await page.keyboard.press('ArrowRight');await node.focus();
 const focus=await node.evaluate(n=>{const r=n.getBoundingClientRect(),s=getComputedStyle(n),extent=parseFloat(s.outlineWidth)+parseFloat(s.outlineOffset);const clip={left:0,top:0,right:innerWidth,bottom:innerHeight};for(let p=n.parentElement;p;p=p.parentElement){const s=getComputedStyle(p),b=p.getBoundingClientRect();if(/auto|hidden|clip|scroll/.test(s.overflowX)){clip.left=Math.max(clip.left,b.left);clip.right=Math.min(clip.right,b.right);}if(/auto|hidden|clip|scroll/.test(s.overflowY)){clip.top=Math.max(clip.top,b.top);clip.bottom=Math.min(clip.bottom,b.bottom);}if(p.matches('dialog[open]'))break;}return{visible:n.matches(':focus-visible')&&parseFloat(s.outlineWidth)>=3,extent,unclipped:r.left-extent>=clip.left-.5&&r.right+extent<=clip.right+.5&&r.top-extent>=clip.top-.5&&r.bottom+extent<=clip.bottom+.5};});
 assert.ok(focus.visible&&focus.unclipped,JSON.stringify({label,...focus}));return focus;
}

async function ancestor(page,label){
 const bar=page.locator('dialog[open] .breadcrumb-bar').last();
 const scope=await bar.count()?bar:page.locator('.p0-header .breadcrumb-bar');
 let link=scope.locator('.crumbs').getByRole('link',{name:label,exact:true});
 if(!await link.isVisible()){
  await scope.getByLabel('上级导航',{exact:true}).click();
  link=scope.getByRole('navigation',{name:'上级位置'}).getByRole('link',{name:label,exact:true});
 }
 await link.scrollIntoViewIfNeeded();
 const box=await link.evaluate(n=>{const r=n.getBoundingClientRect();return {width:r.width,height:r.height,hit:n.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))};});
 assert.ok(box.width>=44&&box.height>=36&&box.hit,JSON.stringify({label,...box}));
 await focusBounds(page,link,label);
 return link;
}
async function targets(page,selector,label){
 const records=[];
 for(const node of await page.locator(selector).all()){
  if(!await node.isVisible()||await node.isDisabled())continue;
  await node.scrollIntoViewIfNeeded();
  const r=await node.evaluate(n=>{const r=n.getBoundingClientRect();return{label:n.getAttribute('aria-label')??n.textContent,width:r.width,height:r.height,hit:n.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))};});
  assert.ok(r.width>=44&&r.height>=44&&r.hit,JSON.stringify({label,...r}));r.focus=await focusBounds(page,node,r.label);records.push(r);
 }
 assert.ok(records.length>0,label+' must check actual controls');return records;
}
module.exports=async({page,api,origin,out,book,chapter,section,provider,expectTrail,pass,evidence})=>{
 const bookUrl=`/books/${book.id}`,chapterUrl=`${bookUrl}/chapters/${chapter.id}`,sectionUrl=`${chapterUrl}/sections/${section.id}`,records=[];
 const title='海岸导航书名与很长的副标题'.repeat(5),chapterTitle='第二章漫长的航行与灯塔'.repeat(5),sectionTitle='没有邮票的信与返回旧码头的路'.repeat(5);
 let current=await api(page,'GET',bookUrl);await api(page,'PATCH',bookUrl,{title},{'If-Match':`"${current.version}"`});
 current=await api(page,'GET',bookUrl);let c=current.chapters.find(c=>c.id===chapter.id);
 await api(page,'PATCH',`/chapters/${c.id}`,{title:chapterTitle},{'If-Match':`"${c.version}"`});
 current=await api(page,'GET',bookUrl);c=current.chapters.find(c=>c.id===chapter.id);const s=c.sections.find(s=>s.id===section.id);
 await api(page,'PATCH',`/sections/${s.id}`,{title:sectionTitle},{'If-Match':`"${s.version}"`});
 for(const width of [320,390,767,768,769,1024,1440])for(const theme of ['dark','light']){
  await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});
  await page.goto(origin+sectionUrl);await page.locator('.p0-body').waitFor();await expectTrail(['书库',title,chapterTitle,sectionTitle]);
  const readable=await page.locator('.p0-header .crumbs').evaluate(ol=>[...ol.querySelectorAll('a:not(.crumbs-up),[aria-current]')].filter(n=>n.getClientRects().length).map(n=>{const s=getComputedStyle(n),canvas=document.createElement('canvas'),ctx=canvas.getContext('2d');ctx.font=`${s.fontWeight} ${s.fontSize} ${s.fontFamily}`;return{text:n.textContent,available:n.clientWidth-parseFloat(s.paddingLeft)-parseFloat(s.paddingRight),required:Math.min(56,ctx.measureText(n.textContent).width)};}));
  assert.ok(readable.length);for(const r of readable)assert.ok(r.available>=r.required-1,JSON.stringify({width,theme,...r}));
  assert.equal(await page.locator('.reader-pager').isVisible(),width>=768);
  assert.equal(await page.locator('.section-main .p0-pager').isVisible(),width<768);
  const controls=await targets(page,'.section-header button,.section-header a,.section-sidebar>.brand,.section-main .p0-pager a','reader controls');
  for(const [label,url] of [[chapterTitle,chapterUrl],[title,bookUrl],['书库','/library']]){
   const link=await ancestor(page,label);await link.focus();await page.keyboard.press('Enter');await page.waitForURL(origin+url);await page.locator(url==='/library'?'.library-toolbar':'.book-page').waitFor();
   await page.goto(origin+sectionUrl);await page.locator('.p0-body').waitFor();
  }
  const hierarchy=page.locator('.p0-header .crumbs-overflow');
  if(await hierarchy.isVisible()){
   const summary=hierarchy.locator('summary'),links=hierarchy.locator('nav a');
   await summary.focus();await page.keyboard.press('Enter');await links.first().focus();await page.keyboard.press('Tab');assert.notEqual(await hierarchy.getAttribute('open'),null,'focus inside ancestors keeps the menu open');
   await links.last().focus();
   for(let i=0;i<5;i++){await page.keyboard.press('Tab');if(await page.evaluate(()=>!!document.activeElement.closest('.section-header')))break;}
   assert.equal(await hierarchy.getAttribute('open'),null,'Tab into toolbar closes ancestor popup');
   assert.ok(await page.evaluate(()=>{const n=document.activeElement,r=n.getBoundingClientRect();return !!n.closest('.section-header')&&n.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));}));
   await summary.focus();await page.keyboard.press('Enter');await links.first().focus();await page.keyboard.press('Shift+Tab');assert.notEqual(await hierarchy.getAttribute('open'),null);
   await page.keyboard.press('Shift+Tab');assert.equal(await hierarchy.getAttribute('open'),null,'Shift+Tab outside hierarchy closes it');
   await summary.focus();await page.keyboard.press('Enter');await page.keyboard.press('Escape');assert.equal(await summary.evaluate(n=>n===document.activeElement),true);
  }
  // Tab starts at skip, traverses the visible directory on desktop, then the
  // hierarchy/current-location controls before reaching reader actions.
  await page.locator('.skip').focus();const order=[];
  for(let i=0;i<40;i++){await page.keyboard.press('Tab');const step=await page.evaluate(()=>({tag:document.activeElement.tagName,sidebar:!!document.activeElement.closest('.section-sidebar'),trail:!!document.activeElement.closest('.breadcrumb-bar'),tools:!!document.activeElement.closest('.section-header')}));order.push(step);if(step.tools)break;}
  assert.ok(order.some(s=>s.trail),JSON.stringify({width,order}));assert.ok(order.at(-1).tools);if(width>=768)assert.ok(order[0].sidebar);
  await page.screenshot({path:path.join(out,`ux01-long-reader-${width}-${theme}.png`)});records.push({width,theme,readable,controls,order});
 }
 fs.writeFileSync(path.join(out,'ux01-readable-targets.json'),JSON.stringify(records,null,2));
 pass('long reader titles remain readable with keyboard-accessible ancestors and 44px controls across breakpoint and both themes');

 // Restore names before running the inherited fixture expectations.
 current=await api(page,'GET',bookUrl);await api(page,'PATCH',bookUrl,{title:'导航验收书'},{'If-Match':`"${current.version}"`});
 current=await api(page,'GET',bookUrl);c=current.chapters.find(c=>c.id===chapter.id);await api(page,'PATCH',`/chapters/${c.id}`,{title:'第2章'},{'If-Match':`"${c.version}"`});
 current=await api(page,'GET',bookUrl);c=current.chapters.find(c=>c.id===chapter.id);await api(page,'PATCH',`/sections/${section.id}`,{title:'导航验收节'},{'If-Match':`"${c.sections.find(s=>s.id===section.id).version}"`});

 // Use enough chapters to produce a genuine prior scroll position, and delay
 // the directory response on POP so a late chapter effect cannot win.
 let historyBook=await api(page,'POST','/books',{title:'历史位置与移动章节导航的很长书名'.repeat(4),author:'合成作者'});
 for(let i=0;i<24;i++)historyBook=await api(page,'POST',`/books/${historyBook.id}/chapters`,{title:`位置第${i+1}章`},{'If-Match':`"${historyBook.version}"`});
 const historyChapter=historyBook.chapters[6],historyUrl=`/books/${historyBook.id}/chapters/${historyChapter.id}`;
 for(const width of [320,390]){
  await page.setViewportSize({width,height:900});await page.goto(origin+historyUrl);await page.waitForFunction(id=>document.activeElement.id===`chapter-heading-${id}`,historyChapter.id);
  const geometry=await page.evaluate(id=>{const header=document.querySelector('.p0-header').getBoundingClientRect(),chapter=document.getElementById('chapter-'+id).getBoundingClientRect(),heading=document.getElementById('chapter-heading-'+id).getBoundingClientRect();return{headerBottom:header.bottom,chapterTop:chapter.top,headingTop:heading.top,scroll:scrollY};},historyChapter.id);
  assert.ok(geometry.scroll>50&&geometry.chapterTop>=geometry.headerBottom+7&&geometry.headingTop>=geometry.headerBottom+5,JSON.stringify({width,...geometry}));
  await page.setViewportSize({width:width===320?390:768,height:900});await page.waitForFunction(()=>Math.abs(parseFloat(getComputedStyle(document.querySelector('.p0-chapter')).top)-document.querySelector('.p0-header').getBoundingClientRect().height)<=1);
 }
 pass('long scrollable mobile chapter anchors and focus clear the measured sticky header across resize');
 await page.setViewportSize({width:1440,height:900});await page.goto(origin+historyUrl);await page.locator(`#chapter-heading-${historyChapter.id}`).waitFor();
 await page.waitForFunction(id=>document.activeElement.id===`chapter-heading-${id}`,historyChapter.id);
 await page.evaluate(()=>{document.getElementById('book-search').focus({preventScroll:true});scrollTo(0,180);});const y=await page.evaluate(()=>scrollY);assert.ok(y>50);
 await page.locator('.app-sidebar').first().getByRole('link',{name:'书签',exact:true}).evaluate(a=>a.click());await page.waitForURL(origin+'/bookmarks');
 let release;const held=new Promise(resolve=>release=resolve);await page.route(`**/api/v1/books/${historyBook.id}`,async route=>{await held;await route.continue();});
 await page.goBack();await page.waitForURL(origin+historyUrl);release();await page.locator('.book-page').waitFor();await page.unroute(`**/api/v1/books/${historyBook.id}`);
 await page.waitForTimeout(150);assert.equal(await page.evaluate(()=>scrollY),y);assert.equal(await page.evaluate(()=>document.activeElement.id),'book-search');
 await page.goForward();await page.waitForURL(origin+'/bookmarks');await page.goBack();await page.locator('.book-page').waitFor();await page.waitForTimeout(150);assert.equal(await page.evaluate(()=>scrollY),y);
 pass('async chapter POP restores prior scroll and focus without a late anchor jump; Back and Forward retain history');

 for(const width of [320,390,768,1440]){
  await page.setViewportSize({width,height:900});await page.goto(origin+sectionUrl);await page.locator('.p0-body').waitFor();
  await page.getByRole('button',{name:'本节操作',exact:true}).click();await page.getByRole('menuitem',{name:'编辑正文',exact:true}).click();await page.locator('#section-text').fill('尚未保存的导航草稿');
  await (await ancestor(page,'导航验收书')).click();await page.getByRole('heading',{name:'放弃这一节的修改？',exact:true}).waitFor();await page.getByRole('button',{name:'取消',exact:true}).click();assert.equal(await page.locator('#section-text').inputValue(),'尚未保存的导航草稿');
  await (await ancestor(page,'导航验收书')).click();await page.getByRole('button',{name:'放弃修改',exact:true}).click();await page.waitForURL(origin+bookUrl);
  await page.goto(origin+sectionUrl);await page.locator('.p0-body').waitFor();await page.getByRole('button',{name:'本节操作',exact:true}).click();await page.getByRole('menuitem',{name:'历史版本',exact:true}).click();await page.locator('.history-version').first().waitFor();
  await page.locator('.section-workspace[open]').getByRole('button',{name:'回到阅读',exact:true}).click();await page.waitForFunction(()=>document.activeElement.getAttribute('aria-label')==='本节操作');
 }
 pass('dirty editor ancestors cancel or discard correctly and history returns to the original reader action at all four widths');

 const beforeErrors=evidence.errors.length;
 const missing='00000000-0000-4000-8000-000000009999';
 for(const width of [320,768]){
  await page.setViewportSize({width,height:900});await page.goto(`${origin}/books/${missing}/chapters/${missing}/add`);await page.getByRole('heading',{name:'找不到这个页面',exact:true}).waitFor();assert.equal(await page.title(),'找不到这个页面 | 听书架');
  assert.equal(await page.locator(`.p0-header a[href*="${missing}"]`).count(),0);await (await ancestor(page,'书库')).click();await page.waitForURL(origin+'/library');
 }
 // Explicit missing-book GETs are expected failures, not hidden browser errors.
 await Promise.all(evidence.pendingConsole);
 const expected=evidence.errors.splice(beforeErrors);assert.ok(expected.every(error=>error.includes(missing)&&/404/.test(error)),JSON.stringify(expected));evidence.expectedHttp.push(...expected);
 await page.route(`**/api/v1/books/${book.id}`,route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'目录暂时没有读出来。'}})}));
 await page.goto(origin+chapterUrl+'/add');await page.getByRole('button',{name:'重试',exact:true}).waitFor();assert.ok(!(await page.title()).includes('找不到'));
 await page.unroute(`**/api/v1/books/${book.id}`);await page.getByRole('button',{name:'重试',exact:true}).click();await expectTrail(['书库','导航验收书','第2章','添加一节']);
 pass('failed context reads remain retryable and recover names without retaining a stale trail');
 pass('add-section missing ancestors produce a 404 title and viable library navigation');
};
module.exports.ancestor=ancestor;
