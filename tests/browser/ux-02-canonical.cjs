const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core'),{executablePath}=require('./design-compare.cjs');
const {api,login,origin,out}=require('./tts-09-support.cjs');
const {installFetchGates,heldResponse}=require('./chapter-delete-gates.cjs');
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});
 const context=await browser.newContext({viewport:{width:1440,height:900},deviceScaleFactor:2,ignoreHTTPSErrors:true});await installFetchGates(context);
 const page=await context.newPage(),peer=await context.newPage(),checks=[],evidence=[],errors=[];
 page.on('pageerror',e=>errors.push(e.message));
 const pass=name=>{checks.push(name);console.log('PASS',name);fs.writeFileSync(path.join(out,'canonical-checks.json'),JSON.stringify(checks,null,2));};
 try{
  assert.equal(browser.version(),'138.0.7204.303');await login(page);await page.locator('.library-toolbar').waitFor();await peer.goto(origin+'/queue');
  let b=await api(peer,'POST','/books',{title:'规范位置验收',author:'合成作者'});
  for(const title of ['原章','当前章','再次移动章'])b=await api(peer,'POST',`/books/${b.id}/chapters`,{title},{'If-Match':`"${b.version}"`});
  const originalText=Array.from({length:80},(_,n)=>`第${n}段，保存的不可变正文。`).join('\n\n'),offset=Array.from(originalText.slice(0,originalText.indexOf('第30段'))).length;
  let section=await api(peer,'POST',`/chapters/${b.chapters[0].id}/sections`,{title:'保存的节',text:originalText},{'If-Match':`"${b.chapters[0].version}"`});
  const saved=section.current_revision.id,source=b.chapters[0].id,current=b.chapters[1].id,next=b.chapters[2].id;
  await api(peer,'POST',`/sections/${section.id}/revisions`,{base_revision_id:saved,text:'当前版本独有正文，与保存的旧版不同。'});
  await api(peer,'PUT',`/books/${b.id}/reading-progress`,{section_id:section.id,revision_id:saved,char_offset:offset,client_ts_ms:Date.now()+1000});
  const address=chapter=>`/books/${b.id}/chapters/${chapter}/sections/${section.id}`;
  async function move(from,to){const directory=await api(peer,'GET',`/books/${b.id}`),old=directory.chapters.find(c=>c.id===from),target=directory.chapters.find(c=>c.id===to);await api(peer,'POST',`/sections/${section.id}/move?expected_chapter_id=${from}`,{target_chapter_id:to,target_chapter_version:target.version},{'If-Match':`"${old.version}"`});}
  async function immutable(reader,chapter,suffix){
   await reader.waitForURL(origin+address(chapter)+suffix);await reader.locator('.p0-body').waitFor();
   assert.equal((await reader.locator('.p0-body p[data-start]').allTextContents()).join('\n'),originalText);
   await reader.getByText('第 1 版正文',{exact:true}).waitFor();assert.equal(new URL(reader.url()).searchParams.get('revision'),saved);assert.equal(new URL(reader.url()).searchParams.get('offset'),String(offset));assert.equal(await reader.locator('.not-found').count(),0);
  }
  await page.goto(origin+'/library');const card=page.locator('.resume-card a');await card.waitFor();const suffix=new URL(await card.getAttribute('href'),origin).search,length=await page.evaluate(()=>history.length);
  await heldResponse(page,`/api/v1/sections/${section.id}/text`,{timeout:20000},async gate=>{
   await card.focus();await page.keyboard.press('Enter');assert.equal(await gate.received(),200);
   await move(source,current);await gate.release();await immutable(page,current,suffix);
  });
  assert.equal(await page.evaluate(()=>history.length),length+1);
  await page.waitForFunction(offset=>{const p=document.querySelector(`.p0-body p[data-start="${offset}"]`),main=document.querySelector('.section-main');return p&&main&&main.scrollTop>100&&Math.abs(p.getBoundingClientRect().top-main.getBoundingClientRect().top)<60;},offset);
  evidence.push({case:'held card text after detail',url:page.url(),revision:saved,offset,historyLength:await page.evaluate(()=>history.length),scroll:await page.locator('.section-main').evaluate(n=>n.scrollTop)});
  await page.goBack();await page.locator('.library-grid').waitFor();assert.equal(new URL(page.url()).pathname,'/library');
  await page.goForward();await immutable(page,current,suffix);pass('held immutable text response after detail plus second-page move arrives at canonical reader with actual saved body/revision/offset and one usable Back entry');
  // Preserve the existing entry view through a POP that itself needs recovery.
  await page.locator('.section-main').evaluate(n=>{n.scrollTop+=150;});const remembered=await page.locator('.section-main').evaluate(n=>n.scrollTop);
  await page.getByRole('link',{name:'听书架首页',exact:true}).click();await page.locator('.library-grid').waitFor();await move(current,next);
  await page.goBack();await immutable(page,next,suffix);await page.waitForFunction(scroll=>Math.abs(document.querySelector('.section-main').scrollTop-scroll)<=2,remembered);
  await page.goForward();await page.locator('.library-grid').waitFor();pass('canonical replace on POP retains the prior reader scroll and does not insert another history entry');
  const direct=await context.newPage(),directSuffix=`?revision=${saved}&offset=${offset}&bookmark=1&context=%E4%B9%A6`;
  await direct.goto(origin+address(source)+directSuffix);await immutable(direct,next,directSuffix);assert.equal(new URL(direct.url()).search,directSuffix);pass('direct stale resume URL recovers only the chapter and preserves the entire search string');
  const beforeChapterDelete=await api(peer,'GET',`/books/${b.id}`);await api(peer,'DELETE',`/chapters/${source}`,undefined,{'If-Match':`"${beforeChapterDelete.version}"`});
  await direct.goto(origin+address(source)+directSuffix);await immutable(direct,next,directSuffix);pass('stale section route still recovers after its former chapter is removed');
  // A history-entry bound produces a retryable read error rather than an endless replace loop.
  const bounded=await context.newPage();await bounded.addInitScript(({scope})=>history.replaceState({...history.state,taleshelfReaderRecovery:{scope,count:3}},'',location.href),{scope:`${b.id}/${section.id}`});
  await bounded.goto(origin+address(source)+directSuffix);await bounded.getByText('阅读位置持续变化，请重新读取。',{exact:true}).waitFor();assert.equal(new URL(bounded.url()).pathname,address(source));await bounded.getByRole('button',{name:'重新读取',exact:true}).click();await immutable(bounded,next,directSuffix);await bounded.close();pass('history-entry redirect bound stops recovery loops and explicit retry starts a fresh bounded attempt');
  const other=await api(peer,'POST','/books',{title:'另一本书'}),wrong=`/books/${other.id}/chapters/${source}/sections/${section.id}`;
  await direct.goto(origin+wrong+directSuffix);await direct.getByRole('heading',{name:'找不到这个页面',exact:true}).waitFor();assert.equal(new URL(direct.url()).pathname,wrong);assert.equal(await direct.locator('.p0-body').count(),0);pass('owned section under a different book route stays not-found and never canonicalizes across books');
  await api(peer,'POST','/admin/users',{username:'canonical-reader',display_name:'合成读者',role:'user',password:'synthetic-reader-password'});
  const foreignContext=await browser.newContext({viewport:{width:390,height:844},ignoreHTTPSErrors:true}),foreign=await foreignContext.newPage();await login(foreign,'canonical-reader','synthetic-reader-password');await foreign.getByRole('heading',{name:'需要修改密码',exact:true}).waitFor();await api(foreign,'POST','/auth/password',{current_password:'synthetic-reader-password',new_password:'synthetic-reader-password-updated'});
  await foreign.goto(origin+address(source)+directSuffix);await foreign.getByRole('heading',{name:'找不到这个页面',exact:true}).waitFor();assert.equal(new URL(foreign.url()).pathname,address(source));assert.equal(await foreign.locator('.p0-body').count(),0);assert.ok(!(await foreign.locator('body').innerText()).includes('规范位置验收'));await foreignContext.close();pass('another owner cannot recover the private section, title or immutable text');
  const directory=await api(peer,'GET',`/books/${b.id}`),parent=directory.chapters.find(c=>c.id===next);await api(peer,'DELETE',`/sections/${section.id}?expected_chapter_id=${next}`,undefined,{'If-Match':`"${parent.version}"`});
  await direct.goto(origin+address(source)+directSuffix);await direct.getByRole('heading',{name:'找不到这个页面',exact:true}).waitFor();assert.equal(new URL(direct.url()).pathname,address(source));assert.equal(await direct.locator('.p0-body').count(),0);await direct.close();pass('removed stale target retains the existing not-found boundary without redirect');
  assert.deepEqual(errors,[]);fs.writeFileSync(path.join(out,'canonical-results.json'),JSON.stringify({source_sha:process.env.SOURCE_SHA,browser:browser.version(),checks,evidence,errors},null,2));
 }catch(error){fs.writeFileSync(path.join(out,'canonical-failure.txt'),String(error)+'\n'+await page.locator('body').innerText().catch(()=>''));await page.screenshot({path:path.join(out,'canonical-failure.png'),timeout:5000}).catch(()=>{});throw error;}finally{await browser.close();}
})().catch(error=>{console.error(error);process.exit(1);});
