const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core');
const readyCopy='逐词字幕已就绪。仍可重新生成这段音频的跟读字幕。';
const origin=process.env.ALIGNMENT_TEST_ORIGIN||'http://127.0.0.1:5173';
async function visibleIds(row){return row.locator('[data-rendition-id]').evaluateAll(nodes=>nodes.filter(n=>{const r=n.getBoundingClientRect();return r.width>0&&r.height>0;}).map(n=>n.dataset.renditionId));}
async function allIds(row){return row.locator('[data-rendition-id]').evaluateAll(nodes=>nodes.map(n=>n.dataset.renditionId));}
(async()=>{
 const browser=await chromium.launch({executablePath:process.env.THORIUM_PATH||'/usr/bin/thorium-browser',args:['--no-sandbox','--disable-dev-shm-usage']});
 const out=process.env.EVIDENCE_DIR;fs.mkdirSync(out,{recursive:true});const checks=[],errors=[];
 for(const width of [320,390,768,1440])for(const theme of ['dark','light'])for(const surface of ['version','admin']){
  const context=await browser.newContext({viewport:{width,height:900},deviceScaleFactor:2,colorScheme:theme,hasTouch:width<1024});const page=await context.newPage();
  page.on('pageerror',e=>errors.push(e.message));page.on('console',m=>{if(m.type()==='error')errors.push(m.text());});
  const response=await page.goto(`${origin}/tests/alignment.html?surface=${surface}&theme=${theme}`);assert.ok(response.ok(),await page.locator('body').innerText());await page.evaluate(()=>document.fonts.ready);
  if(surface==='version'){
   if(width<1024)await page.getByRole('button',{name:'本节音频',exact:true}).click();
   let row=width<1024?page.getByRole('dialog'):page.locator('.alignment-fixture-desktop');
   await row.locator('[data-rendition-id="hd"]').waitFor();
   const hd=row.locator('[data-rendition-id="hd"]'),turbo=row.locator('[data-rendition-id="turbo"]'),ara=row.locator('[data-rendition-id="ara"]');
   await hd.getByText('已选定',{exact:true}).waitFor();
   assert.deepEqual(await visibleIds(row),['hd']);
   assert.equal(await turbo.isVisible(),false);assert.equal(await ara.isVisible(),false);
   assert.deepEqual((await allIds(row)).sort(),['ara','hd','turbo']);
   let toggle=row.getByRole('button',{name:/其他已生成语音（2）/});
   await toggle.waitFor();assert.equal(await toggle.getAttribute('aria-expanded'),'false');
   // Ready captions use the check icon; the planned copy appears on hover, keyboard focus or tap.
   const ready=hd.getByRole('button',{name:'逐词字幕已就绪',exact:true});await ready.waitFor();
   assert.equal(await row.getByRole('tooltip').count(),0);
   assert.equal(await hd.getByText('逐词字幕已就绪',{exact:false}).count(),0);
   await ready.hover();assert.equal(await row.getByRole('tooltip').innerText(),readyCopy);await page.mouse.move(0,0);await row.getByRole('tooltip').waitFor({state:'detached'});
   await ready.focus();assert.equal(await row.getByRole('tooltip').innerText(),readyCopy);await ready.evaluate(n=>n.blur());await row.getByRole('tooltip').waitFor({state:'detached'});
   const activateReady=()=>width<1024?ready.tap():ready.click();
   await activateReady();assert.equal(await row.getByRole('tooltip').innerText(),readyCopy);await activateReady();await row.getByRole('tooltip').waitFor({state:'detached'});
   await toggle.click();assert.equal(await toggle.getAttribute('aria-expanded'),'true');
   await turbo.waitFor();assert.equal(await turbo.isVisible(),true);assert.equal(await ara.isVisible(),true);
   assert.deepEqual(await visibleIds(row),['hd','turbo','ara']);
   const indentation=await row.locator('.section-audio-others-body').evaluate(n=>parseFloat(getComputedStyle(n).paddingLeft));assert.ok(indentation>0,'expanded other versions are indented');
   await row.getByRole('button',{name:/版本的操作/}).first().click();
   const menu=page.getByRole('menu');await menu.waitFor();assert.deepEqual(await menu.getByRole('menuitem').allTextContents(),['取消选定','重新生成跟读字幕','删除']);
   await page.keyboard.press('End');assert.equal(await page.evaluate(()=>document.activeElement.textContent),'删除');await page.keyboard.press('Home');assert.equal(await page.evaluate(()=>document.activeElement.textContent),'取消选定');
   await page.keyboard.press('ArrowDown');assert.equal(await page.evaluate(()=>document.activeElement.textContent),'重新生成跟读字幕');
   await page.screenshot({path:path.join(out,`${surface}-${width}-${theme}.png`),fullPage:true});
   await page.keyboard.press('Enter');await hd.getByText('轮到后自动生成，音频仍可播放。').waitFor();assert.equal(await page.evaluate(()=>window.alignmentFixture.counts().forceCalls),1);
   if(width===390){const sheet=page.getByRole('dialog');await sheet.getByText('轮到后自动生成，音频仍可播放。').waitFor();await page.keyboard.press('Escape');await sheet.waitFor({state:'hidden'});assert.equal(await page.evaluate(()=>document.activeElement.textContent),'本节音频');await page.getByRole('button',{name:'本节音频',exact:true}).click();row=page.getByRole('dialog');await row.locator('[data-rendition-id="hd"]').waitFor();}
   // Switch selection: the new version pins to the top, the old one returns to the list with no duplicate or omission.
   if(!await row.locator('[data-rendition-id="turbo"]').isVisible())await row.getByRole('button',{name:/其他已生成语音（2）/}).click();
   await row.locator('[data-rendition-id="turbo"] .action-menu>button').click();await page.getByRole('menuitem',{name:'设为本节播放版本',exact:true}).click();
   await row.locator('[data-rendition-id="turbo"]').getByText('已选定',{exact:true}).waitFor();
   assert.deepEqual(await visibleIds(row),['turbo']);assert.equal(new Set(await allIds(row)).size,3);
   toggle=row.getByRole('button',{name:/其他已生成语音（2）/});await toggle.waitFor();assert.equal(await toggle.getAttribute('aria-expanded'),'false');
   await toggle.click();assert.deepEqual((await visibleIds(row)).sort(),['ara','hd','turbo']);assert.equal(new Set(await allIds(row)).size,3);
   const before=await page.evaluate(()=>window.alignmentFixture.counts());
   await row.locator('[data-rendition-id="hd"] .rendition-hit').click();
   const after=await page.evaluate(()=>window.alignmentFixture.counts());
   assert.equal(after.playCalls,before.playCalls+1);assert.equal(after.selectCalls,before.selectCalls);
   assert.equal(await row.locator('[data-rendition-id="turbo"]').getByText('已选定',{exact:true}).count(),1);
  }else{
   await page.getByText(/共 42 个版本/).waitFor();await page.screenshot({path:path.join(out,`${surface}-${width}-${theme}.png`),fullPage:true});
   await page.getByRole('button',{name:'批量补算',exact:true}).click();await page.getByRole('button',{name:'确认批量补算',exact:true}).click();await page.getByText(/本次新增排队 12 个版本/).waitFor();assert.equal(await page.evaluate(()=>window.alignmentFixture.counts().backfillCalls),1);
   await page.getByText(/14 个排队、挂起或处理中/).waitFor();
  }
  const overflow=await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth);assert.equal(overflow,false,`${surface} ${width} ${theme}`);checks.push({surface,width,theme,overflow});await context.close();
 }
 async function scenario({width,theme,scenario}){
  const context=await browser.newContext({viewport:{width,height:900},deviceScaleFactor:2,colorScheme:theme,hasTouch:width<1024});const page=await context.newPage();
  page.on('pageerror',e=>errors.push(e.message));page.on('console',m=>{if(m.type()==='error')errors.push(m.text());});
  const response=await page.goto(`${origin}/tests/alignment.html?surface=version&theme=${theme}&scenario=${scenario}`);assert.ok(response.ok(),await page.locator('body').innerText());await page.evaluate(()=>document.fonts.ready);
  if(width<1024)await page.getByRole('button',{name:'本节音频',exact:true}).click();
  const row=width<1024?page.getByRole('dialog'):page.locator('.alignment-fixture-desktop');
  await row.locator('[data-rendition-id]').first().waitFor();
  return {context,page,row};
 }
 {
  const {context,page,row}=await scenario({width:390,theme:'dark',scenario:'unselected'});
  assert.deepEqual((await visibleIds(row)).sort(),['ara','hd','turbo']);
  const toggle=row.getByRole('button',{name:/其他已生成语音（3）/});await toggle.waitFor();assert.equal(await toggle.getAttribute('aria-expanded'),'true');
  assert.equal(await row.getByText('已选定',{exact:true}).count(),0);assert.equal(await page.evaluate(()=>window.alignmentFixture.counts().selectCalls),0);
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);checks.push({scenario:'unselected',width:390,theme:'dark'});await context.close();
 }
 {
  const {context,page,row}=await scenario({width:1440,theme:'light',scenario:'single'});
  await row.getByRole('button',{name:'逐词字幕已就绪',exact:true}).waitFor();
  assert.deepEqual(await visibleIds(row),['hd']);assert.equal(await row.getByRole('button',{name:/其他已生成语音/}).count(),0);assert.equal(await row.locator('[data-rendition-id]').count(),1);
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);checks.push({scenario:'single',width:1440,theme:'light'});await context.close();
 }
 {
  const {context,page,row}=await scenario({width:1440,theme:'dark',scenario:'revisions'});
  await row.getByRole('button',{name:/其他已生成语音（2）/}).click();
  await row.getByRole('heading',{name:'旧版本音频（第 1 版正文）',exact:true}).waitFor();
  await row.getByText('正文已修改，这段音频可能与当前内容不一致。',{exact:true}).waitFor();
  assert.equal(await row.locator('[data-rendition-id="ara"]').isVisible(),true);assert.deepEqual((await visibleIds(row)).sort(),['ara','hd','turbo']);
  checks.push({scenario:'revisions',width:1440,theme:'dark'});await context.close();
 }
 {
  const {context,page,row}=await scenario({width:390,theme:'dark',scenario:'selectedOld'});
  await row.getByRole('heading',{name:'旧版本音频（第 1 版正文）',exact:true}).waitFor();
  const selected=row.locator('.section-audio-selected');await selected.getByText('正文已修改，这段音频可能与当前内容不一致。',{exact:true}).waitFor();
  assert.equal(await selected.getByRole('button',{name:'播放旧版本 Ara',exact:true}).count(),1);
  const toggle=row.getByRole('button',{name:/其他已生成语音（2）/});assert.equal(await toggle.getAttribute('aria-expanded'),'false');
  await toggle.click();await row.locator('[data-rendition-id="hd"]').waitFor();assert.equal(await row.locator('.section-audio-others-body').getByText('旧版本音频').count(),0);
  checks.push({scenario:'selectedOld',width:390,theme:'dark'});await context.close();
 }
 {
  const {context,row}=await scenario({width:390,theme:'light',scenario:'mediaIssues'});
  await row.getByText('含 2 个异常').waitFor();
  await row.getByRole('button',{name:/其他已生成语音（2）/}).tap();
  for(const [id,reason] of [['turbo','漏读'],['ara','复读']]){
   const card=row.locator(`[data-rendition-id="${id}"]`);
   await card.getByRole('button',{name:'逐词字幕已就绪',exact:true}).waitFor();
   await card.getByRole('img',{name:'音频异常',exact:true}).waitFor();
   await card.locator('.rendition-diagnostic').getByText(reason).waitFor();
   await card.getByRole('button',{name:new RegExp('确认'+reason+' · 查看或复查')}).waitFor();
  }
  checks.push({scenario:'mediaIssues',width:390,theme:'light'});await context.close();
 }
 {
  const {context,page,row}=await scenario({width:390,theme:'dark',scenario:'issues'});
  const toggle=row.getByRole('button',{name:/其他已生成语音（2）/});await row.getByText('含 2 个异常').waitFor();
  assert.equal(await toggle.getAttribute('aria-expanded'),'false');assert.equal(await row.locator('.rendition-diagnostic:visible').count(),0);
  await toggle.click();await row.locator('[data-rendition-id="turbo"]').waitFor();
  assert.equal(await row.locator('.rendition-diagnostic:visible').count(),2);
  await row.getByRole('img',{name:'字幕和音频异常',exact:true}).waitFor();await row.getByRole('img',{name:'音频异常',exact:true}).waitFor();
  const turbo=row.locator('[data-rendition-id="turbo"]'),ara=row.locator('[data-rendition-id="ara"]');
  await turbo.getByText('跟读字幕生成失败，可以重试',{exact:false}).waitFor();await turbo.getByText('本机语音识别暂时无法连接。',{exact:true}).waitFor();
  await turbo.getByText('音频可能缺字',{exact:false}).waitFor();await turbo.getByRole('button',{name:'重试生成字幕',exact:true}).waitFor();
  const araReady=ara.getByRole('button',{name:'逐词字幕已就绪',exact:true});await araReady.waitFor();await ara.getByText('音频可能缺字',{exact:false}).waitFor();
  await araReady.tap();assert.equal(await row.getByRole('tooltip').innerText(),readyCopy);assert.equal(await ara.getByText('音频可能缺字',{exact:false}).count(),1);
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  const overflow=await row.locator('[data-rendition-id]').evaluateAll(nodes=>nodes.every(n=>n.scrollWidth<=n.clientWidth+1));assert.equal(overflow,true,'narrow anomaly details wrap inside cards');
  await page.evaluate(()=>{
   for(const id of ['turbo','ara'])window.alignmentFixture.setAlignment(id,{status:'done',granularity:'word'});
   document.dispatchEvent(new Event('visibilitychange'));
  });
  await row.locator('.rendition-diagnostic').first().waitFor({state:'detached'});
  assert.equal(await toggle.getAttribute('aria-expanded'),'true');
  assert.doesNotMatch(await toggle.innerText(),/异常/);
  await row.locator('[data-rendition-id="turbo"]').getByRole('button',{name:'逐词字幕已就绪',exact:true}).waitFor();
  assert.equal(await row.getByRole('img',{name:'字幕和音频异常',exact:true}).count(),0);assert.equal(await row.getByRole('img',{name:'音频异常',exact:true}).count(),0);assert.equal(await row.locator('.rendition-diagnostic').count(),0);
  checks.push({scenario:'issues',width:390,theme:'dark'});await context.close();
 }
 assert.deepEqual(errors,[]);fs.writeFileSync(path.join(out,'verification.json'),JSON.stringify({browser:browser.version(),checks,errors},null,2));await browser.close();console.log(`Thorium: ${checks.length} layout/theme cases passed`);
})().catch(error=>{console.error(error);process.exit(1);});
