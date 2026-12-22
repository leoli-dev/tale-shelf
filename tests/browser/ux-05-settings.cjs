const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core');
const {executablePath,compare}=require('./design-compare.cjs');
const {Evidence}=require('./core-01-evidence.cjs');
const {api,login,done,generate,origin,out}=require('./tts-09-support.cjs');
const checks=[],pairs=[],endpoint='**/api/v1/me/preferences';
const defaults={style:'reading-room',reader_background:'theme',reader_text:'theme',theme:'system',font_family:'serif',font_size:18,line_height:1.8,reader_width:'medium',playback_rate:1};
function log(name,details={}){checks.push({name,...details});fs.writeFileSync(path.join(out,'checks.json'),JSON.stringify(checks,null,2));console.log('PASS',name);}
const wait=ms=>new Promise(r=>setTimeout(r,ms));
async function until(fn){for(let i=0;i<150;i++){if(await fn())return;await wait(50);}throw Error('Expected state did not arrive');}
async function prefs(page){return api(page,'GET','/me/preferences');}
async function remote(page,patch){const r=await page.request.get(origin+'/api/v1/me/preferences');return api(page,'PATCH','/me/preferences',patch,{'If-Match':r.headers().etag});}
async function saved(page){await page.getByText('已保存',{exact:true}).waitFor();}
async function choose(page,group,name){await page.getByRole('radiogroup',{name:group,exact:true}).getByRole('radio',{name,exact:true}).check();}
async function visit(page,href){await page.evaluate(href=>{const a=document.createElement('a');a.href=href;document.body.append(a);a.click();a.remove();},href);}
async function keyboardRange(page,label,count){await page.getByRole('slider',{name:label,exact:true}).focus();for(let i=0;i<Math.abs(count);i++)await page.keyboard.press(count>0?'ArrowRight':'ArrowLeft');}

(async()=>{
 fs.mkdirSync(out,{recursive:true});const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage','--autoplay-policy=no-user-gesture-required']});assert.equal(browser.version(),'138.0.7204.303');
 const context=await browser.newContext({viewport:{width:1440,height:900},deviceScaleFactor:2,colorScheme:'dark',ignoreHTTPSErrors:true});
 await context.addInitScript(()=>{const original=window.fetch;window.preferenceFetches=[];window.preferenceInputs=[];document.addEventListener('input',event=>{const n=event.target;if(n instanceof HTMLInputElement&&n.closest('.reader-settings')){const input={at:Date.now(),monotonic:performance.now(),label:n.getAttribute('aria-label'),value:n.value};window.preferenceInputs.push(input);setTimeout(()=>{input.after200={at:Date.now(),patches:window.preferenceFetches.filter(r=>r.method==='PATCH').length};},200);}},true);window.fetch=(...args)=>{if(String(args[0]).includes('/me/preferences'))window.preferenceFetches.push({at:Date.now(),monotonic:performance.now(),method:args[1]?.method,keepalive:args[1]?.keepalive});return original(...args);};});
 const page=await context.newPage(),evidence=new Evidence(browser),patches=[];evidence.observe(page);
 page.on('request',r=>{if(r.url().endsWith('/me/preferences')&&r.method()==='PATCH')patches.push({body:r.postDataJSON(),etag:r.headers()['if-match'],time:Date.now()});});
 try{
  await login(page);await page.locator('.library-toolbar').waitFor();await page.goto(origin+'/settings');await page.getByRole('slider').first().waitFor();
  assert.equal(await page.getByRole('button',{name:'保存设置',exact:true}).count(),0);assert.equal(await page.getByRole('button',{name:'读取当前设置',exact:true}).count(),0);
  const slider=page.getByRole('slider',{name:'正文字号（像素）',exact:true}),box=await slider.boundingBox(),before=patches.length;
  await page.mouse.move(box.x+box.width*4/18,box.y+box.height/2);await page.mouse.down();
  await page.mouse.move(box.x+box.width*14/18,box.y+box.height/2,{steps:22});
  const during=Number(await slider.inputValue());assert.ok(during>18);assert.equal(await page.locator('.reader-settings-preview-text').evaluate(n=>getComputedStyle(n).fontSize),`${during}px`);
  await page.mouse.up();await saved(page);assert.equal(patches.length-before,1);assert.deepEqual(patches.at(-1).body,{font_size:during});assert.ok(patches.at(-1).etag);log('real pointer drag is immediate and sends one partial PATCH',{patch:patches.at(-1)});
  await choose(page,'明暗模式','浅色');assert.equal(await page.evaluate(()=>document.documentElement.dataset.theme),'light');await saved(page);await page.waitForTimeout(2100);assert.equal(await page.locator('.reader-settings-status').innerText(),'');log('theme applies immediately and success clears after two seconds');

  let release,seen;const held=new Promise(r=>release=r),observed=new Promise(r=>seen=r);let heldOnce=false;
  const hold=async route=>{if(route.request().method()!=='PATCH'||heldOnce)return route.continue();heldOnce=true;const response=await route.fetch();seen();await held;await route.fulfill({response});};
  await page.route(endpoint,hold);await keyboardRange(page,'正文行高',1);await observed;
  await choose(page,'正文字体','黑体');const liveSize=Number(await slider.inputValue());await keyboardRange(page,'正文字号（像素）',-1);
  assert.equal(await page.getByRole('radio',{name:'黑体',exact:true}).isEnabled(),true);release();await saved(page);await until(async()=>{const p=await prefs(page);return p.font_family==='sans'&&p.font_size===liveSize-1&&p.line_height===1.9;});
  await page.unroute(endpoint,hold);assert.equal(await page.getByRole('radio',{name:'黑体',exact:true}).isChecked(),true);log('edits during a held response remain live and persist with the successor ETag',{patches:patches.slice(-2)});

  const authoritative={...defaults,theme:'dark',font_size:16,line_height:2.1,playback_rate:1.35};await remote(page,authoritative);
  await choose(page,'正文宽度','宽');await page.getByText('设置已在别处修改，已更新为最新',{exact:true}).waitFor();
  assert.deepEqual(await prefs(page),authoritative);assert.equal(await slider.inputValue(),'16');assert.equal(await page.getByRole('radio',{name:'中',exact:true}).isChecked(),true);assert.equal(await page.getByRole('radio',{name:'黑体',exact:true}).isChecked(),false);
  assert.equal(await page.getByRole('radiogroup',{name:'默认播放速度'}).getByRole('radio',{checked:true}).count(),0);await page.getByText('当前默认速度：1.35×',{exact:true}).waitFor();
  const legacyStart=patches.length;await choose(page,'正文字体','黑体');await saved(page);assert.deepEqual(patches[legacyStart].body,{font_family:'sans'});assert.equal((await prefs(page)).playback_rate,1.35);log('412 reconciles every preference exactly and an off-preset rate is never silently rounded');

  const fail=async route=>route.request().method()==='PATCH'?route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成中断'}})}):route.continue();await page.route(endpoint,fail);
  await choose(page,'正文宽度','窄');await page.getByRole('button',{name:'没能保存，重试',exact:true}).waitFor();await page.screenshot({path:path.join(out,'retry-state.png'),fullPage:true});
  await page.unroute(endpoint,fail);const count=patches.length;await page.getByRole('button',{name:'没能保存，重试',exact:true}).click();await saved(page);assert.equal(patches.length,count+1);assert.equal((await prefs(page)).reader_width,'narrow');log('failed preference write keeps the draft and retry sends a real write');

  await page.evaluate(()=>{window.preferenceFetches=[];});
  await choose(page,'默认播放速度','1.5×');const hideCount=patches.length;await page.evaluate(()=>window.dispatchEvent(new Event('pagehide')));await saved(page);assert.equal(patches.length,hideCount+1);assert.equal(await page.evaluate(()=>window.preferenceFetches.some(r=>r.method==='PATCH'&&r.keepalive===true)),true);await page.evaluate(()=>window.dispatchEvent(new Event('pageshow')));log('pagehide flushes the unsent draft immediately with keepalive');
  await keyboardRange(page,'正文字号（像素）',1);await visit(page,'/library');await page.locator('.library-toolbar').waitFor();await until(async()=>(await prefs(page)).font_size===17);await visit(page,'/settings');await slider.waitFor();assert.equal(await slider.inputValue(),'17');await page.reload();await slider.waitFor();assert.equal(await slider.inputValue(),'17');log('queued changes survive internal navigation and reload');

  let b=await api(page,'POST','/books',{title:'UX05 合成书'});b=await api(page,'POST',`/books/${b.id}/chapters`,{title:'合成章'},{'If-Match':`"${b.version}"`});const c=b.chapters[0],s=await api(page,'POST',`/chapters/${c.id}/sections`,{title:'合成节',text:'潮水退去时，石阶才露出最后一级。'},{'If-Match':`"${c.version}"`});
  await visit(page,`/books/${b.id}/chapters/${c.id}/sections/${s.id}`);await page.getByRole('button',{name:'阅读设置',exact:true}).click();await page.getByRole('dialog').waitFor();
  assert.equal(await page.getByRole('slider',{name:'正文字号（像素）'}).inputValue(),'17');await keyboardRange(page,'正文字号（像素）',1);await choose(page,'正文宽度','宽');await saved(page);await page.keyboard.press('Escape');assert.equal(await page.getByRole('button',{name:'阅读设置',exact:true}).evaluate(n=>n===document.activeElement),true);
  await visit(page,'/settings');await slider.waitFor();assert.equal(await slider.inputValue(),'18');assert.equal(await page.getByRole('radio',{name:'宽',exact:true}).isChecked(),true);log('Aa and Settings share live preferences, autosave and focus restoration');
  const provider=await api(page,'POST','/admin/tts/providers',{kind:'fake',label:'UX05 合成音频'}),model=(await api(page,'GET',`/admin/tts/providers/${provider.id}/models`)).items.find(m=>m.model_key==='fake-fast');
  const enabled=await api(page,'PATCH',`/admin/tts/models/${model.id}`,{enabled:true,default_voice_key:'fake-low'});await done(page,(await generate(page,s,enabled)).id);
  let other=await api(page,'POST','/books',{title:'UX05 第二本合成书'});other=await api(page,'POST',`/books/${other.id}/chapters`,{title:'合成章'},{'If-Match':`"${other.version}"`});const oc=other.chapters[0],os=await api(page,'POST',`/chapters/${oc.id}/sections`,{title:'另一节',text:'用于播放速度检查的合成正文。'.repeat(16)},{'If-Match':`"${oc.version}"`});await done(page,(await generate(page,os,enabled)).id);
  const audio=page.locator('audio:not([data-preview-audio])'),rate=page.getByLabel('播放速度',{exact:true});
  const openAudio=async(book,chapter,section)=>{await visit(page,`/books/${book}/chapters/${chapter}/sections/${section}`);await page.locator('.section-audio-main > button').click();await until(async()=>audio.evaluate(a=>!!a.getAttribute('src')&&a.readyState>=2));await audio.evaluate(a=>a.pause());};
  await openAudio(b.id,c.id,s.id);assert.equal(await audio.evaluate(a=>a.playbackRate),1.5);await rate.selectOption('1.35');await until(async()=>(await prefs(page)).playback_rate===1.35);
  await visit(page,'/settings');await slider.waitFor();await choose(page,'默认播放速度','2×');await saved(page);assert.equal(await audio.evaluate(a=>a.playbackRate),1.35);
  await openAudio(other.id,oc.id,os.id);assert.equal(await audio.evaluate(a=>a.playbackRate),2);await openAudio(b.id,c.id,s.id);assert.equal(await audio.evaluate(a=>a.playbackRate),1.35);
  await visit(page,'/settings');await slider.waitFor();let playerRelease,playerSeen;const playerHeld=new Promise(r=>playerRelease=r),playerObserved=new Promise(r=>playerSeen=r);let playerOnce=false;
  const playerHold=async route=>{if(route.request().method()!=='PATCH'||playerOnce)return route.continue();playerOnce=true;const response=await route.fetch();playerSeen();await playerHeld;await route.fulfill({response});};
  await page.route(endpoint,playerHold);await keyboardRange(page,'正文行高',-1);await playerObserved;await rate.selectOption('1.25');await choose(page,'正文字体','宋体');playerRelease();await until(async()=>{const p=await prefs(page);return p.line_height===2&&p.playback_rate===1.25&&p.font_family==='serif';});await page.unroute(endpoint,playerHold);assert.equal(await audio.evaluate(a=>a.playbackRate),1.25);log('native player retains current and remembered book rates, uses the new default for new books and serializes a player rate edit with held form edits');
  await page.reload();await slider.waitFor();
  await require('./ux-05-repair.cjs')({page,browser,api,prefs,remote,defaults,choose,keyboardRange,saved,visit,slider,log,out,evidence,book:b.id,chapter:c.id,section:s.id,otherBook:other.id,otherChapter:oc.id,otherSection:os.id});
  for(const item of [b,other]){const latest=await api(page,'GET',`/books/${item.id}`);await api(page,'DELETE',`/books/${item.id}`,undefined,{'If-Match':`"${latest.version}"`});await api(page,'DELETE',`/trash/books/${item.id}`,undefined,{'If-Match':`"${latest.version+1}"`});}const source=await page.request.get(origin+`/api/v1/admin/tts/providers/${provider.id}`);await api(page,'DELETE',`/admin/tts/providers/${provider.id}`,undefined,{'If-Match':source.headers().etag});

  await remote(page,defaults);await page.reload();await slider.waitFor();await evidence.matrix(page,'UX05 Settings');
  for(const width of [320,390,768,1440]){
   await page.setViewportSize({width,height:width===390?844:900});
   const widths=[];for(const label of ['窄','中','宽']){await choose(page,'正文宽度',label);widths.push(await page.locator('.reader-settings-preview-text').evaluate(n=>n.getBoundingClientRect().width));}assert.ok(widths[0]<widths[1]&&widths[1]<widths[2]);
   const targets=await page.locator('.reader-settings input').evaluateAll(ns=>ns.map(n=>{const r=n.getBoundingClientRect();return {name:n.getAttribute('aria-label')||n.value,width:r.width,height:r.height};}));assert.ok(targets.every(r=>r.width>=44&&r.height>=44),JSON.stringify({width,targets}));
   assert.equal(await page.locator('.reader-settings-preview').evaluate(n=>getComputedStyle(n).position),width>=1024?'sticky':'static');
   await page.keyboard.press('Tab');await page.getByRole('radio',{name:'浅色',exact:true}).focus();
   assert.equal(await page.getByRole('radio',{name:'浅色',exact:true}).evaluate(n=>{const s=getComputedStyle(n.nextElementSibling);return s.outlineStyle==='solid'&&parseFloat(s.outlineWidth)>=3;}),true);
   await choose(page,'正文宽度','中');await page.waitForTimeout(350);await until(async()=>(await prefs(page)).reader_width==='medium');log('reflow, width geometry, keyboard focus and 44 px targets',{width,targets,widths});
  }
  await remote(page,defaults);await page.reload();await slider.waitFor();
  for(const [width,theme,file]of [[1440,'dark','settings-1440.png'],[1440,'light','settings-1440-light.png'],[390,'dark','settings-390.png']]){
   await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);await page.evaluate(()=>document.fonts.ready);
   const actual=path.join(out,`settings-${width}-${theme}.png`);await page.screenshot({path:actual,fullPage:true});pairs.push({name:`settings-${width}-${theme}`,design:'/design/ui-reference/png/'+file,actual,viewport:page.viewportSize(),theme});
  }
  await page.getByRole('button',{name:'修改密码',exact:true}).click();await page.getByLabel('当前密码',{exact:true}).waitFor();assert.equal(await page.getByLabel('当前密码',{exact:true}).evaluate(n=>n===document.activeElement),true);await page.screenshot({path:path.join(out,'password-flow.png'),fullPage:true});log('account card retains the existing password form and initial focus');

  await page.setViewportSize({width:1440,height:900});await api(page,'POST','/admin/users',{username:'ux05partner',display_name:'合成用户',role:'user',password:'synthetic-partner-password'});
  let actorRelease,actorSeen;const actorHeld=new Promise(r=>actorRelease=r),actorObserved=new Promise(r=>actorSeen=r);let actorOnce=false;
  const actorHold=async route=>{if(route.request().method()!=='PATCH'||actorOnce)return route.continue();actorOnce=true;const response=await route.fetch();actorSeen();await actorHeld;await route.fulfill({response}).catch(()=>{});};
  await page.route(endpoint,actorHold);await keyboardRange(page,'正文字号（像素）',6);await actorObserved;await page.getByRole('button',{name:'退出登录',exact:true}).click();await page.getByLabel('用户名',{exact:true}).waitFor();
  await page.getByLabel('用户名',{exact:true}).fill('ux05partner');await page.getByLabel('密码',{exact:true}).fill('synthetic-partner-password');await page.getByRole('button',{name:'登录',exact:true}).click();await page.getByLabel('当前密码',{exact:true}).fill('synthetic-partner-password');await page.getByLabel('新密码',{exact:true}).fill('synthetic-partner-next-password');await page.getByLabel('确认新密码',{exact:true}).fill('synthetic-partner-next-password');await page.getByRole('button',{name:'保存新密码',exact:true}).click();await slider.waitFor();
  await visit(page,'/settings');await slider.waitFor();actorRelease();await page.waitForTimeout(500);assert.equal(await slider.inputValue(),'18');assert.deepEqual(await prefs(page),defaults);await page.unroute(endpoint,actorHold);log('late previous-actor PATCH response cannot alter the next account, whose password flow completes');
  await page.getByRole('button',{name:'修改密码',exact:true}).click();await page.getByLabel('当前密码',{exact:true}).fill('synthetic-partner-next-password');await page.getByLabel('新密码',{exact:true}).fill('synthetic-partner-final-password');await page.getByLabel('确认新密码',{exact:true}).fill('synthetic-partner-final-password');await page.getByRole('button',{name:'保存新密码',exact:true}).click();await page.getByRole('status').filter({hasText:'密码已修改。'}).waitFor();assert.equal(await page.getByRole('button',{name:'修改密码',exact:true}).getAttribute('aria-expanded'),'false');await page.setViewportSize({width:390,height:844});await page.screenshot({path:path.join(out,'voluntary-password-success-390.png'),fullPage:true});log('voluntary password change retains its visible success confirmation after the Settings remount');
  const adminContext=await browser.newContext({ignoreHTTPSErrors:true}),adminPage=await adminContext.newPage();await login(adminPage);await adminPage.locator('.library-toolbar').waitFor();await remote(adminPage,defaults);await adminContext.close();
  await evidence.finish();await compare(browser,pairs);fs.writeFileSync(path.join(out,'manifest.json'),JSON.stringify({sourceSha:process.env.SOURCE_SHA,browser:await browser.version(),checks,pairs,patches},null,2));
 }catch(error){fs.writeFileSync(path.join(out,'failure.json'),JSON.stringify({error:String(error),checks,url:page.url(),text:await page.locator('body').innerText()},null,2));await page.screenshot({path:path.join(out,'failure.png'),fullPage:true}).catch(()=>{});throw error;}
 finally{await browser.close();}
})().catch(error=>{console.error(error);process.exit(1);});
