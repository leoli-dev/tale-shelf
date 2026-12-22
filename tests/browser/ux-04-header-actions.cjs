const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {api,out}=require('./tts-09-support.cjs');

async function headerActions(page,url,section,width,log){
 if(width!==320&&width!==390)return;
 for(const theme of ['dark','light']){
  await page.goto(url);await page.locator('.p0-body').waitFor();await page.getByText('3 个书签',{exact:true}).waitFor();
  await page.evaluate(theme=>{document.documentElement.dataset.preferenceTheme=theme;window.dispatchEvent(new Event('taleshelf:theme'));},theme);
  await page.evaluate(()=>document.fonts.ready);
  const add=page.getByRole('button',{name:'添加书签',exact:true}),list=page.getByRole('button',{name:/^本节书签（/});
  const inspect=async button=>button.evaluate(n=>{const svg=n.querySelector('svg'),r=n.getBoundingClientRect(),s=svg.getBoundingClientRect();return {label:n.getAttribute('aria-label'),title:n.title,path:svg.querySelector('path').getAttribute('d'),viewBox:svg.getAttribute('viewBox'),stroke:getComputedStyle(svg).stroke,strokeWidth:getComputedStyle(svg).strokeWidth,svgWidth:s.width,svgHeight:s.height,width:r.width,height:r.height,hit:n.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)),visible:getComputedStyle(svg).visibility==='visible'&&getComputedStyle(svg).display!=='none'};});
  const glyphs={add:await inspect(add),list:await inspect(list)};
  assert.equal(glyphs.add.path,'M6 4h12v17l-6-4-6 4z M9 10h6 M12 7v6');
  assert.equal(glyphs.list.path,'M6 4h12v17l-6-4-6 4z');
  assert.notEqual(glyphs.add.path,glyphs.list.path);
  assert.equal(glyphs.add.title,'添加书签：选中文字或当前位置');assert.equal(glyphs.list.title,'本节书签：打开书签列表');
  for(const glyph of Object.values(glyphs)){assert.ok(glyph.width>=44&&glyph.height>=44&&glyph.hit&&glyph.visible);assert.ok(glyph.svgWidth>=18&&glyph.svgHeight>=18);assert.equal(glyph.viewBox,'0 0 24 24');assert.notEqual(glyph.stroke,'none');}
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  await page.screenshot({path:path.join(out,`header-actions-${width}-${theme}.png`)});
  await page.locator('.p0-header').screenshot({path:path.join(out,`header-glyphs-${width}-${theme}.png`)});
  let writes=0;const count=request=>{if(request.method()==='POST'&&new URL(request.url()).pathname==='/api/v1/bookmarks')writes++;};page.on('request',count);
  const before=(await api(page,'GET',`/bookmarks?section_id=${section.id}&order=position`)).items;
  try{
   await list.click();await page.getByRole('dialog',{name:'本节书签',exact:true}).waitFor();
   assert.equal(writes,0);assert.deepEqual((await api(page,'GET',`/bookmarks?section_id=${section.id}&order=position`)).items,before);
   await page.keyboard.press('Escape');assert.equal(await list.evaluate(n=>n===document.activeElement),true);
   const expected=await page.locator('p[data-start]').nth(1).evaluate(p=>{const node=p.querySelector('.reading-paragraph-text').firstChild,range=document.createRange();range.setStart(node,3);range.setEnd(node,6);getSelection().removeAllRanges();getSelection().addRange(range);return Number(p.dataset.start)+3;});
   let release,seen;const gate=new Promise(r=>release=r),observed=new Promise(r=>seen=r);
   const hold=async route=>{seen();await gate;await route.continue();};await page.route('**/api/v1/bookmarks',hold);
   try{
    await add.click();await observed;assert.equal(await add.isDisabled(),true);assert.equal(await add.getAttribute('title'),'正在处理，请稍候');assert.equal(await add.getAttribute('aria-description'),'正在处理，请稍候');
    await add.evaluate(n=>n.click());assert.equal(writes,1);await page.screenshot({path:path.join(out,`header-busy-${width}-${theme}.png`)});release();
    await page.getByRole('dialog',{name:'书签已添加',exact:true}).waitFor();await page.keyboard.press('Escape');assert.equal(await add.evaluate(n=>n===document.activeElement),true);
   }finally{release();await page.unroute('**/api/v1/bookmarks',hold);}
   const after=(await api(page,'GET',`/bookmarks?section_id=${section.id}&order=position`)).items,created=after.filter(b=>!before.some(old=>old.id===b.id));
   assert.equal(writes,1);assert.equal(after.length,before.length+1);assert.equal(created.length,1);assert.equal(created[0].char_offset,expected);
   assert.equal(await add.getAttribute('title'),'添加书签：选中文字或当前位置');
   log(`distinct-header-glyphs-list-read-only-selected-add-once-${width}-${theme}`,{glyphs,writes,listWrites:0,expected,actual:created[0].char_offset,before:before.length,after:after.length,overflow:false});
   fs.writeFileSync(path.join(out,`header-actions-${width}-${theme}.json`),JSON.stringify({glyphs,writes,listWrites:0,expected,actual:created[0].char_offset},null,2));
   await api(page,'DELETE',`/bookmarks/${created[0].id}`);
  }finally{page.off('request',count);}
 }
 await page.goto(url);await page.locator('.p0-body').waitFor();await page.getByText('3 个书签',{exact:true}).waitFor();
}
module.exports={headerActions};
