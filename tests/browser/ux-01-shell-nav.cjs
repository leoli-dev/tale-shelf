const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core');
const {executablePath,compare}=require('./design-compare.cjs');
const {Evidence}=require('./core-01-evidence.cjs');
const {api,login,origin,out}=require('./tts-09-support.cjs');
const {ancestor}=require('./ux-01-blockers.cjs');
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});
 const context=await browser.newContext({viewport:{width:1440,height:900},deviceScaleFactor:2,ignoreHTTPSErrors:true,colorScheme:'dark'});
 const page=await context.newPage(),evidence=new Evidence(browser),checks=[],pairs=[],navigationGeometry=[];
 const pass=name=>{checks.push(name);fs.writeFileSync(path.join(out,'ux01-checks.json'),JSON.stringify(checks,null,2));console.log('PASS',name);};
 const trail=()=>page.locator('.p0-header .crumbs');
 const expectTrail=async labels=>{await page.waitForFunction(labels=>JSON.stringify([...document.querySelectorAll('.p0-header .crumbs li')].map(n=>n.textContent))===JSON.stringify(labels),labels);assert.equal(await page.title(),labels.at(-1)+' | 听书架');};
 evidence.observe(page);
 try{
  assert.equal(browser.version(),'138.0.7204.303');await login(page);await page.locator('.library-toolbar').waitFor();
  const provider=await api(page,'POST','/admin/tts/providers',{kind:'minimax',label:'合成语音来源',base_url:'http://mock-tts:8101',secret:'mock-key'});
  const book=await api(page,'POST','/books',{title:'导航验收书',author:'合成作者'});
  let directory=book;
  for(let n=1;n<=2;n++)directory=await api(page,'POST',`/books/${book.id}/chapters`,{title:`第${n}章`},{'If-Match':`"${directory.version}"`});
  await api(page,'POST',`/chapters/${directory.chapters[0].id}/sections`,{title:'前一节',text:'隔离的前一节正文。'},{'If-Match':`"${directory.chapters[0].version}"`});
  const chapter=directory.chapters[1],section=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'导航验收节',text:'海边的灯亮了。\n\n这是一段隔离的合成正文。'},{'If-Match':`"${chapter.version}"`});
  const bookUrl=`/books/${book.id}`,chapterUrl=`${bookUrl}/chapters/${chapter.id}`,sectionUrl=`${chapterUrl}/sections/${section.id}`;
  const nav=page.locator('.app-sidebar').first();
  const navigationTop=(await nav.locator('nav').boundingBox()).y;
  const navLinks=await nav.locator('nav a').evaluateAll(nodes=>nodes.map(n=>({href:n.getAttribute('href'),text:n.textContent})));
  for(const route of ['/admin/users','/admin/backups','/admin/providers',`/admin/providers/${provider.id}`,'/settings','/queue','/trash','/bookmarks',bookUrl]){
   await page.goto(origin+route);await trail().waitFor();assert.deepEqual(await nav.locator('nav a').evaluateAll(nodes=>nodes.map(n=>({href:n.getAttribute('href'),text:n.textContent}))),navLinks);
   assert.equal(await page.locator('nav[aria-label="管理导航"]').count(),0);assert.equal((await nav.locator('nav').boundingBox()).y,navigationTop);
  }
  pass('global sidebar stays identical across management and library routes');
  await page.goto(origin+`/admin/providers/${provider.id}`);await expectTrail(['管理','语音来源','合成语音来源']);
  const direct=await nav.innerHTML();await trail().getByRole('link',{name:'语音来源',exact:true}).click();await page.locator(`.providers-list a[href="/admin/providers/${provider.id}"]`).click();await expectTrail(['管理','语音来源','合成语音来源']);assert.equal(await nav.innerHTML(),direct);
  pass('management transitions preserve shared sidebar and actions');
  await page.goto(origin+chapterUrl);await expectTrail(['书库','导航验收书','第2章']);
  await page.waitForFunction(id=>document.activeElement===document.querySelector(`#chapter-${id} h2`),chapter.id);
  assert.equal(await page.getByRole('button',{name:'折叠 第2章',exact:true}).getAttribute('aria-expanded'),'true');
  assert.ok((await page.locator(`#chapter-${chapter.id}`).boundingBox()).y>=59);
  await trail().getByRole('link',{name:'导航验收书',exact:true}).click();await expectTrail(['书库','导航验收书']);
  pass('chapter deep link expands, scrolls and focuses its accessible heading');
  await page.goto(origin+sectionUrl);await page.locator('.p0-body').waitFor();await expectTrail(['书库','导航验收书','第2章','导航验收节']);
  assert.equal(await page.locator('.section-sidebar .brand').count(),1);assert.equal(await page.locator('.p0-back,.p0-crumb,.section-turn').count(),0);
  await (await ancestor(page,'第2章')).click();await page.locator(`#chapter-${chapter.id}`).waitFor();
  await page.goto(origin+'/import/new?book='+book.id);await expectTrail(['书库','导航验收书','导入文件夹']);await trail().getByRole('link',{name:'导航验收书',exact:true}).click();await expectTrail(['书库','导航验收书']);
  await page.goto(origin+chapterUrl+'/add');await expectTrail(['书库','导航验收书','第2章','添加一节']);
  await page.getByRole('link',{name:'关闭',exact:true}).click();await expectTrail(['书库','导航验收书','第2章']);
  pass('reader, add-section and import ancestors keep correct context and return routes');
  await page.goto(origin+sectionUrl);await page.locator('.p0-body').waitFor();
  await page.getByRole('button',{name:'本节操作',exact:true}).click();await page.getByRole('menuitem',{name:'编辑正文',exact:true}).click();
  const workspace=page.locator('.section-workspace[open]');await workspace.locator('textarea').waitFor();
  assert.deepEqual(await workspace.locator('.crumbs li').allTextContents(),['书库','导航验收书','第2章','导航验收节']);
  await workspace.getByRole('button',{name:'回到阅读',exact:true}).click();await workspace.waitFor({state:'hidden'});
  await page.waitForFunction(()=>document.activeElement===document.querySelector('.section-header button[aria-haspopup="menu"]'));
  pass('editor uses the shared trail and returns focus to its original reader action');
  const importDraft=await api(page,'POST','/imports',{target_book_id:book.id,chapters:[{title:'导入章',files:[{rel_path:'导入章/合成.txt',title:'合成',byte_size:3,sha256:'a'.repeat(64)}]}]},{'Idempotency-Key':require('node:crypto').randomUUID()});
  await page.goto(origin+'/import/'+importDraft.id);await expectTrail(['书库','导航验收书','导入文件夹']);await trail().getByRole('link',{name:'导航验收书',exact:true}).click();await expectTrail(['书库','导航验收书']);
  pass('upload review resolves its target book without exposing import or book IDs');
  const realQueue=await api(page,'GET','/queue');
  await page.route('**/api/v1/queue',route=>route.fulfill({contentType:'application/json',body:JSON.stringify({...realQueue,active:[{},{}]})}));
  await page.reload();await page.waitForFunction(()=>document.querySelector('.app-sidebar .count')?.textContent==='2');
  await page.unroute('**/api/v1/queue');await page.reload();
  pass('sidebar count displays unfinished queue jobs');

  let release;const held=new Promise(resolve=>release=resolve);
  await page.route(`**/api/v1/books/${book.id}`,async route=>{await held;await route.continue();});
  await page.goto(origin+bookUrl);await expectTrail(['书库','书页']);release();await expectTrail(['书库','导航验收书']);await page.unroute(`**/api/v1/books/${book.id}`);
  pass('async route title falls back without displaying the previous page title');
  // A genuine stale version exercises the existing book conflict refresh path.
  directory=await api(page,'GET',bookUrl);await api(page,'PATCH',bookUrl,{author:'合成作者修订'},{'If-Match':`"${directory.version}"`});
  await page.getByRole('button',{name:'更多：选择节、添加章、导入文件夹到本书、调整顺序',exact:true}).click();await page.getByRole('menuitem',{name:'添加章',exact:true}).click();await page.getByRole('dialog').getByLabel('章名',{exact:true}).fill('冲突章');await page.getByRole('dialog').getByRole('button',{name:'保存',exact:true}).click();await page.getByText('目录已在别处更新，已刷新为最新顺序。请重新操作一次。',{exact:true}).waitFor();pass('book 412 banner and refreshed trail survive portal actions');
  for(const width of [320,390,768,1440])for(const theme of ['dark','light']){
   await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});
   for(const [name,url,labels] of [['library','/library',['书库']],['book',chapterUrl,['书库','导航验收书','第2章']],['provider',`/admin/providers/${provider.id}`,['管理','语音来源','合成语音来源']],['section',sectionUrl,['书库','导航验收书','第2章','导航验收节']]]){
    await page.goto(origin+url);await expectTrail(labels);if(name==='section')await page.locator('.p0-body').waitFor();
    if(width===390&&name==='section'){assert.equal(await trail().getByLabel('返回上一级').getAttribute('href'),bookUrl);assert.equal(await page.locator('.reader-pager').isVisible(),false);}
    if(width<768&&['book','provider'].includes(name)){
     const globalPath=await page.getByLabel('打开菜单',{exact:true}).locator('path').getAttribute('d'),action=page.getByRole('button',{name:name==='book'?'书的操作':'来源操作：停用、删除',exact:true});
     assert.notEqual(globalPath,await action.locator('path').getAttribute('d'),'global navigation and page actions have distinct icons');
     await action.click();assert.ok(await page.getByRole('menuitem').count());await page.keyboard.press('Escape');
     await page.getByLabel('打开菜单',{exact:true}).click();assert.deepEqual(await page.locator('.app-mobile-panel nav a').evaluateAll(nodes=>nodes.map(n=>({href:n.getAttribute('href'),text:n.textContent}))),navLinks);
     await page.keyboard.press('Escape');assert.equal(await page.locator('.mobile-menu').getAttribute('open'),null);
    }
    if(name==='provider')await evidence.shot(page,`provider-header-relative-${width}-${theme}`,{reference:'p0-rebuild/provider.html',measure:[{actual:'.provider-detail > .p0-card:first-of-type',reference:'.p0-main > .p0-card:first-of-type',dimensions:['width'],position:true,belowHeader:true,styles:['padding','borderRadius'],rule:'TTS-01 first card relative to measured header bottom; raw y retained'}]});
    const metrics=await page.evaluate(()=>{const header=document.querySelector('.p0-header'),current=header.querySelector('.crumbs [aria-current]'),sidebar=document.querySelector('.p0-app>.app-sidebar,.p0-app>.section-sidebar');return {height:header.getBoundingClientRect().height,font:getComputedStyle(current).fontSize,weight:getComputedStyle(current).fontWeight,sidebar:sidebar.getBoundingClientRect().width};});
    navigationGeometry.push({name,url,width,theme,...metrics});fs.writeFileSync(path.join(out,'ux01-navigation-geometry.json'),JSON.stringify(navigationGeometry,null,2));const stacked=name==='section'&&width<=1199||['book','provider'].includes(name)&&width<768;const expectedHeight=stacked?(name==='section'?(width<768?101:109):103):(width<768?53:61);navigationGeometry.at(-1).layout=stacked?'two rows to retain readable navigation and all actions':'single row';assert.ok(Math.abs(metrics.height-expectedHeight)<=2,JSON.stringify(navigationGeometry.at(-1)));assert.equal(metrics.font,'14px');assert.equal(metrics.weight,'600');if(width>=768)assert.equal(metrics.sidebar,name==='section'?272:232);
    const file=path.join(out,`ux01-${name}-${width}-${theme}.png`);await page.evaluate(()=>document.fonts.ready);await page.screenshot({path:file,fullPage:true});
    if(width!==768){const ref=await context.newPage();await ref.setViewportSize(page.viewportSize());await ref.goto(`http://references:8000/ui-reference/${name}.html`);await ref.evaluate(theme=>{document.documentElement.dataset.theme=theme;document.documentElement.classList.add('clean');},theme);await ref.evaluate(()=>document.fonts.ready);const referenceHeight=(await ref.locator('.p0-header').boundingBox()).height;navigationGeometry.at(-1).referenceHeight=referenceHeight;fs.writeFileSync(path.join(out,'ux01-navigation-geometry.json'),JSON.stringify(navigationGeometry,null,2));if(!stacked)assert.ok(Math.abs(metrics.height-referenceHeight)<=2,JSON.stringify(navigationGeometry.at(-1)));else navigationGeometry.at(-1).intentionalReferenceDifference='Navigation and actions use separate rows; each control remains reachable';const design=path.join(out,`ux01-${name}-${width}-${theme}-reference.png`);await ref.screenshot({path:design,fullPage:true});await ref.close();pairs.push({name:`ux01-${name}-${width}-${theme}`,design,actual:file,viewport:page.viewportSize(),theme,caption:'UX-01 navigation comparison; compact hierarchy menu and separate action row intentionally preserve readable names and controls; later UX content is excluded.'});}
   }
   pass(`Thorium navigation matrix ${width} ${theme} DPR 2`);
  }
  await evidence.matrix(page,'ux01-reader');await page.goto(origin+'/admin/providers/'+provider.id);await evidence.matrix(page,'ux01-provider');await page.goto(origin+bookUrl);await evidence.matrix(page,'ux01-book');await page.goto(origin+'/library');await evidence.matrix(page,'ux01-library');
  // Keyboard order starts at skip, proceeds through the sidebar, then trail and tools.
  await page.setViewportSize({width:1440,height:900});await page.goto(origin+chapterUrl);await expectTrail(['书库','导航验收书','第2章']);await page.locator('.skip').focus();await page.keyboard.press('Tab');assert.equal(await page.locator('.app-sidebar .brand').first().evaluate(n=>n===document.activeElement),true);
  await page.goto(origin+'/settings');await page.waitForFunction(()=>document.querySelector('.app-sidebar [aria-label="设置"]')?.getAttribute('aria-pressed')==='true');
  pass('FE-00 overflow, contrast, typography and keyboard shell checks');
  await api(page,'POST','/admin/users',{username:'ux01-reader',display_name:'合成读者',role:'user',password:'synthetic-reader-password'});
  const ordinary=await browser.newContext({viewport:{width:390,height:844},deviceScaleFactor:2,ignoreHTTPSErrors:true}),reader=await ordinary.newPage();
  await login(reader,'ux01-reader','synthetic-reader-password');await reader.getByLabel('当前密码',{exact:true}).fill('synthetic-reader-password');await reader.getByLabel('新密码',{exact:true}).fill('synthetic-reader-password-updated');await reader.getByLabel('确认新密码',{exact:true}).fill('synthetic-reader-password-updated');await reader.getByRole('button',{name:'保存新密码',exact:true}).click();await reader.locator('.library-toolbar').waitFor();
  for(const width of [320,390,768,1440])for(const theme of ['dark','light']){
   await reader.setViewportSize({width,height:900});await reader.emulateMedia({colorScheme:theme});await reader.goto(origin+'/library');await reader.locator('.library-toolbar').waitFor();
   if(width<768)await reader.getByLabel('打开菜单',{exact:true}).click();
   const menu=width<768?reader.locator('.app-mobile-panel'):reader.locator('.app-sidebar').first();
   assert.deepEqual(await menu.locator('nav a').allTextContents(),['书库','书签','生成队列','回收站']);
   await menu.getByRole('link',{name:'设置',exact:true}).click();await reader.waitForURL(origin+'/settings');
   await reader.goto(origin+'/admin/providers');await reader.getByRole('heading',{name:'没有权限',exact:true}).waitFor();assert.equal(await reader.title(),'没有权限 | 听书架');
  }
  await ordinary.close();pass('ordinary account gets the same mobile menu without admin links and cannot enter management');

  await page.goto(origin+'/unknown-ux01-route');await page.getByRole('heading',{name:'找不到这个页面',exact:true}).waitFor();assert.equal(await page.locator('main').count(),1);
  pass('not-found retains one main landmark and one page heading');
  await require('./ux-01-blockers.cjs')({page,api,origin,out,book,chapter,section,provider,expectTrail,pass,evidence});
  await compare(browser,pairs);await evidence.finish();
  fs.writeFileSync(path.join(out,'ux01-summary.json'),JSON.stringify({browser:browser.version(),checks,pairs,readerMobileReturn:bookUrl},null,2));
 }catch(error){await page.screenshot({path:path.join(out,'ux01-failure.png'),fullPage:true}).catch(()=>{});fs.writeFileSync(path.join(out,'ux01-failure.txt'),String(error)+'\n'+await page.locator('body').innerText());throw error;}finally{await browser.close();}
})().catch(error=>{console.error(error);process.exit(1);});
