const assert=require('node:assert/strict');
const {api,configurePreset,generate,done,playing,until,origin}=require('./tts-09-support.cjs');
module.exports=async({page,a,b,model,models,makeBook,media,ready,writes,log})=>{
 const spa=async url=>{await page.evaluate(url=>{const link=document.createElement('a');link.href=url;document.body.append(link);link.click();link.remove();},url);await page.waitForURL(url);await page.locator(new URL(url).pathname==='/library'?'.library-toolbar':'.section-main').waitFor();};
 const selected=async id=>{await page.waitForFunction(id=>{const a=document.querySelector('audio:not([data-preview-audio])');return a?.dataset.rendition===id&&a.readyState>=1&&a.paused;},id);};
 const listening=async book=>{const response=await page.request.get(`${origin}/api/v1/books/${book}/listening`);assert.ok([200,404].includes(response.status()));return {status:response.status(),body:await response.json()};};
 await page.setViewportSize({width:390,height:844});await page.goto(a.url(a.section));await ready();
 await page.locator('.p0-capsule button[aria-label="播放"]').tap();await playing(page);
 await page.locator('.p0-capsule button[aria-label="暂停"]').click();await page.waitForTimeout(300);const pausedWrites=writes();
 await spa(b.url(b.section));await page.waitForTimeout(3500);assert.equal(await media().getAttribute('data-rendition'),a.rid);assert.equal(await media().evaluate(a=>a.paused),true);assert.equal(writes(),pausedWrites);log('paused-A-survives-opening-B');
 await page.reload();await ready();await selected(b.rid);
 const beforeWrites=writes(),beforeListenA=await listening(a.book.id),beforeListenB=await listening(b.book.id);
 const beforeProgressB=await api(page,'GET',`/playback/progress?rendition_ids=${b.rid}`);
 const alternate=await configurePreset(page,models.items.find(m=>m.model_key==='speech-2.8-hd'),{voice_key:'旁白_温柔',options:{speed:1.1},name:'替代合成声音',warm:false});
 const job=await generate(page,b.section,alternate);await done(page,job.id);
 let audio=await api(page,'GET',`/sections/${b.section.id}/audio`),alternateId=audio.effective_rendition_id;assert.notEqual(alternateId,b.rid);
 await selected(alternateId);await ready();
 await api(page,'PUT',`/sections/${b.section.id}/audio/selection`,{rendition_id:b.rid});await selected(b.rid);
 await api(page,'PUT',`/sections/${b.section.id}/audio/selection`,{rendition_id:alternateId});await selected(alternateId);
 assert.equal(writes(),beforeWrites);log('same-URL-effective-rendition-changes-stay-unplayed',{first:b.rid,alternate:alternateId});
 // Clear selection so the normal latest-current policy chooses revision 2 audio.
 await api(page,'PUT',`/sections/${b.section.id}/audio/selection`,{rendition_id:null});
 const old=await api(page,'GET',`/sections/${b.section.id}`),oldRevision=old.current_revision.id;
 const oldText=await page.locator('.rl-body').innerText();
 const revision=await api(page,'POST',`/sections/${b.section.id}/revisions`,{base_revision_id:oldRevision,text:'新修订合成标记。\n'+oldText});
 const newRevision=revision.current_revision.id;
 const currentJob=await generate(page,b.section,model);await done(page,currentJob.id);
 audio=await api(page,'GET',`/sections/${b.section.id}/audio`);const currentId=audio.effective_rendition_id;assert.notEqual(currentId,alternateId);
 await page.waitForTimeout(3500);
 assert.equal(await page.locator('.section-main').getAttribute('data-reader-revision'),oldRevision);assert.equal(await page.locator('.rl-body').innerText(),oldText);
 assert.equal(await page.locator('.p0-player').count(),0);assert.equal(await media().getAttribute('src'),null);assert.equal(writes(),beforeWrites);log('new-revision-audio-is-not-prepared-against-visible-old-body',{oldRevision,newRevision,currentId});
 await page.reload();await ready();await selected(currentId);assert.equal(await page.locator('.section-main').getAttribute('data-reader-revision'),newRevision);
 // Explicit older-rendition selection remains a visible supported policy.
 await api(page,'PUT',`/sections/${b.section.id}/audio/selection`,{rendition_id:alternateId});await selected(alternateId);await page.getByText('这段音频对应旧版本正文',{exact:false}).waitFor();
 await api(page,'PUT',`/sections/${b.section.id}/audio/selection`,{rendition_id:null});await selected(currentId);await ready();log('coherent-current-revision-and-explicit-old-selection-policy');
 await page.goto(b.url(b.section)+'?revision='+oldRevision);await page.locator(`.section-main[data-reader-revision="${oldRevision}"]`).waitFor();await page.waitForTimeout(3300);assert.equal(await page.locator('.p0-player').count(),0);assert.equal(await media().getAttribute('src'),null);
 await page.goto(b.url(b.section));await ready();
 await page.getByRole('button',{name:'本节操作',exact:true}).click();await page.getByRole('menuitem',{name:'编辑正文',exact:true}).click();await page.locator('#section-text').waitFor();assert.equal(await page.locator('.p0-player').count(),0);assert.equal(await media().getAttribute('src'),null);
 await page.getByRole('button',{name:'回到阅读',exact:true}).click();await ready();assert.equal(writes(),beforeWrites);log('historical-and-edit-transitions-release-unplayed-source');
 // Reading progress is an independent contract and can legitimately advance.
 await spa(origin+'/library');await page.locator('.library-toolbar').waitFor();
 const read=await until(page,()=>api(page,'GET','/me/resume'),r=>r?.kind==='read'&&r.book_id===b.book.id&&r.section_id===b.section.id);
 await page.reload();await page.locator('.library-toolbar').waitFor();await page.locator('.resume-card').waitFor();
 assert.deepEqual(await listening(a.book.id),beforeListenA);assert.deepEqual(await listening(b.book.id),beforeListenB);assert.deepEqual(await api(page,'GET',`/playback/progress?rendition_ids=${b.rid}`),beforeProgressB);
 const books=await api(page,'GET','/books');assert.equal(books.items.find(x=>x.id===b.book.id).has_listening,false);assert.equal(await page.locator(`a[href="/books/${b.book.id}"] .library-listen`).count(),0);assert.equal(writes(),beforeWrites);
 log('library-preserves-listening-while-real-reading-progress-can-change',{resumeKind:read.kind,readingSection:read.section_id,listeningB:beforeListenB.status});
 // Exercise a real native media failure and the existing visible retry.
 const file=`**/api/v1/audio/${currentId}/file`;await page.route(file,route=>route.abort('failed'));
 await page.goto(b.url(b.section));await page.locator('.p0-player [role=status]').filter({hasText:'音频暂时无法播放，请重试。'}).waitFor();assert.equal(await media().evaluate(a=>a.paused),true);assert.equal(writes(),beforeWrites);
 await page.unroute(file);await page.locator('.p0-player').getByRole('button',{name:'重试',exact:true}).click();await playing(page);assert.equal(await media().getAttribute('data-rendition'),currentId);log('native-load-failure-stays-unplayed-and-visible-retry-recovers');
 // A fresh book has no read/listen resume, so the actual BookPage CTA holds
 // a resolved effective rendition and resume:false snapshot for startBookEntry.
 const c=await makeBook('书入口合成验证'),cJob=await generate(page,c.section,alternate);await done(page,cJob.id);
 const cView=await api(page,'GET',`/sections/${c.section.id}/audio`),cAlternate=cView.effective_rendition_id;assert.notEqual(cAlternate,c.rid);
 await api(page,'PUT',`/sections/${c.section.id}/audio/selection`,{rendition_id:c.rid});
 await page.goto(origin+`/books/${c.book.id}`);const cta=page.locator('.book-resume-action');await cta.waitFor();await page.getByRole('button',{name:'开始收听',exact:true}).waitFor();
 await api(page,'PUT',`/sections/${c.section.id}/audio/selection`,{rendition_id:cAlternate});const staleWrites=writes();await cta.click();await page.locator('.p0-player [role=status]').filter({hasText:'收听入口已更新，请重新选择。'}).waitFor();assert.equal(await media().evaluate(a=>a.paused),true);assert.equal(writes(),staleWrites);log('real-book-toolbar-stale-effective-snapshot-is-rejected');
 await page.reload();await page.getByRole('button',{name:'开始收听',exact:true}).click();await playing(page);assert.equal(await media().getAttribute('data-rendition'),cAlternate);assert.ok(await media().evaluate(a=>a.currentTime<2));log('real-book-toolbar-fresh-start-resolves-current-rendition-at-zero');
};
