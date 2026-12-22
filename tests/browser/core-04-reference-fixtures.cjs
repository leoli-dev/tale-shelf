// Bind synthetic content to the locked prototype's existing elements. The raw
// capture precedes this; no original reference file is changed.
module.exports=async(page,ref,name,expectedDiff)=>{
 const data=await page.evaluate(()=>({
  bookTitle:document.querySelector('.p0-bookhero h1')?.textContent,
  bookMeta:[...document.querySelectorAll('.p0-bookhero .p0-meta span')].map(n=>n.textContent),
  chapters:[...document.querySelectorAll('[data-chapter-block]')].map(n=>({title:n.querySelector('.p0-chapter h2').textContent,count:n.querySelector('.p0-chapter .count').textContent,rows:[...n.querySelectorAll('.p0-srow')].map(n=>({title:n.querySelector('a').textContent,index:n.querySelector('.idx').textContent,chars:n.querySelector('.chars').textContent}))})),
  notesTitle:document.querySelector('.workspace-edit-notes h2')?.textContent,
  notesHint:document.querySelector('.workspace-edit-notes>p')?.textContent,
  notesEffect:document.querySelector('.workspace-effects b')?.textContent,
  notesEffectCopy:document.querySelector('.workspace-effects p')?.textContent,
  book:document.querySelector('.section-workspace .sheet-sub')?.textContent,
  title:document.querySelector('.workspace-edit-head h2,.workspace-diff-head h2')?.textContent,
  crumb:document.querySelector('.workspace-crumb')?.textContent,
  count:document.querySelector('.workspace-edit-head small')?.textContent,
  draft:document.querySelector('#section-text')?.value,
  status:document.querySelector('.workspace-message strong')?.innerText,
  sub:document.querySelector('.workspace-message>span>span')?.textContent,
  historyTitle:document.querySelector('.history-preview h2')?.textContent,
  historyCrumb:document.querySelector('.history-preview-meta')?.textContent,
  historyIntro:document.querySelector('.history-intro')?.textContent,
  paragraphs:[...document.querySelectorAll('.history-prose')].map(n=>n.textContent),
  versions:[...document.querySelectorAll('.history-version')].map(n=>({title:n.querySelector('b').textContent,small:[...n.querySelectorAll('small')].map(n=>n.textContent),selected:n.getAttribute('aria-current')==='true',current:!!n.querySelector('.current')})),
  restoreTitle:document.querySelector('.section-restore h2')?.textContent,
  restoreCopy:document.querySelector('.section-restore .confirm-dialog-body>p')?.textContent,
  restoreChange:document.querySelector('.restore-changes li>div')?.innerHTML,
  restoreAction:document.querySelector('.section-restore .ts-primary')?.textContent,
 }));
 if(await page.locator('.workspace-diff-content').count()){require('node:assert/strict').ok(expectedDiff,'Diff comparison requires an independently specified oracle');await require('./core-04-diff-assert.cjs')(page,expectedDiff);data.diffSummary=`${expectedDiff.changed} 段有改动，改后共 ${Array.from(expectedDiff.after).length.toLocaleString()} 字。`;data.diffRows=expectedDiff.rows;}
 await ref.evaluate(({data,name})=>{
  const text=(selector,value)=>{if(value!=null){const n=document.querySelector(selector);if(n)n.textContent=value;}};
  if(data.bookTitle){text('.p0-bookhero h1',data.bookTitle);document.querySelectorAll('.p0-bookhero .p0-meta span').forEach((n,i)=>n.textContent=data.bookMeta[i]??'');const tree=document.querySelector('.p0-tree'),chapter=tree.querySelector(':scope>li').cloneNode(true),row=chapter.querySelector('.p0-srow').cloneNode(true),empty=document.querySelector('.p0-empty')?.cloneNode(true);tree.replaceChildren(...data.chapters.map(c=>{const n=chapter.cloneNode(true);n.querySelector('.p0-chapter h2').textContent=c.title;n.querySelector('.count').textContent=c.count;const list=n.querySelector('.p0-sections');list.replaceChildren(...c.rows.map(s=>{const r=row.cloneNode(true);r.querySelector('a').textContent=s.title;r.querySelector('.idx').textContent=s.index;r.querySelector('.chars').textContent=s.chars;return r;}));if(!c.rows.length&&empty){list.remove();n.append(empty.cloneNode(true));}return n;}));}
  text('.head .bk',data.book);text('.edhead h2',data.title);text('.edhead .crumb',data.crumb);text('.edhead>.hint',data.count);text('.bar .msg b',data.status);text('.bar .msg small',data.sub);
  text('.aside .in>h3',data.notesTitle);text('.aside .in>p',data.notesHint);text('.aside .eff b',data.notesEffect);text('.aside .eff p',data.notesEffectCopy);
  const ta=document.querySelector('.ta');if(ta&&data.draft!=null){ta.value=data.draft;ta.style.removeProperty('height');ta.style.removeProperty('padding-bottom');ta.style.removeProperty('flex');ta.style.removeProperty('align-self');}
  if(data.historyTitle){text('.prev h2',data.historyTitle);text('.prev .crumb',data.historyCrumb);text('.hl .top p',data.historyIntro);const row=document.querySelector('.ver'),list=row?.parentElement;if(row&&list){const template=row.cloneNode(true);list.replaceChildren(...data.versions.map(v=>{const n=template.cloneNode(true);n.className=`ver ${v.current?'cur':''} ${v.selected?'sel':''}`;n.toggleAttribute('aria-current',v.selected);n.querySelector('b').textContent=v.title;n.querySelectorAll('small').forEach((n,i)=>n.textContent=v.small[i]);return n;}));}const p=document.querySelector('.prev .p');if(p){const template=p.cloneNode(false),parent=p.parentElement;parent.querySelectorAll('.p').forEach(n=>n.remove());for(const value of data.paragraphs){const n=template.cloneNode(false);n.textContent=value;if(!value)n.append(document.createElement('br'));parent.append(n);}}}
  if(data.diffRows?.length){const diff=document.querySelector('.diff'),dp=diff.querySelector('.dp').cloneNode(true),fold=diff.querySelector('.fold').cloneNode(true),summary=diff.querySelector('p.hint').cloneNode(true);summary.textContent=data.diffSummary;diff.replaceChildren(summary,...data.diffRows.map(value=>{if('fold' in value){const n=fold.cloneNode(true);n.textContent=`未改动的 ${value.fold} 段`;return n;}const n=dp.cloneNode(true);n.className=`dp ${value.kind!=='unchanged'?'ch':''}`;n.querySelector('.n').textContent=`第 ${value.number} 段`;const tx=n.querySelector('.tx');tx.replaceChildren();const content=document.createElement(value.kind==='removed'?'del':value.kind==='added'?'ins':'span');content.textContent=value.text;if(!value.text)content.append(document.createElement('br'));tx.append(content);return n;}));}
  if(data.restoreTitle){text('.dlg h2',data.restoreTitle);text('.dlg>p',data.restoreCopy);const change=document.querySelector('.dlg .chg li>div');if(change)change.innerHTML=data.restoreChange;text('.dlg .acts .primary',data.restoreAction);}
  if(name==='history-diff'||name.startsWith('b1-history-')){const actions=document.querySelector('.bar .btns');actions.querySelector('.primary')?.remove();text('.bar .btns .btn','返回历史');}
  document.querySelectorAll('.scroll').forEach(n=>{n.style.removeProperty('height');n.style.removeProperty('flex');});
  if(typeof ready==='function')ready();
 },{data,name});
 return{...(expectedDiff?{diffOracle:expectedDiff,validation:'UI positions, content, folds and summary checked against literal expected data before independently constructing reference rows'}:{}),kind:'synthetic-fixture-bindings',scope:'existing locked title, chapter, count, text, revision rows and consequences only; same page state; raw retained',fields:Object.keys(data).filter(k=>data[k]!=null)};
};
