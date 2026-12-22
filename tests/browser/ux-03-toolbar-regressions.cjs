const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
module.exports=async function({page,chapterId,sectionId,scrollSectionId,out,pass}){
 const records=[],handle=()=>page.locator(`[data-reorder-id="${sectionId}"]`);
 for(const theme of ['light','dark'])for(const width of [390,1440]){
  await page.emulateMedia({colorScheme:theme});await page.setViewportSize({width,height:width===390?844:900});
  await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);
  await page.locator(`[data-reorder-id="${scrollSectionId}"]`).evaluate(n=>n.scrollIntoView({block:'center'}));
  await page.waitForFunction(()=>{const bar=document.querySelector('.book-reorder-bar');return Math.abs(parseFloat(getComputedStyle(document.querySelector('.book-page')).getPropertyValue('--reorder-bar-height'))-bar.getBoundingClientRect().height)<.5;});
  const geometry=await page.locator('.book-reorder-bar').evaluate(n=>{const r=n.getBoundingClientRect(),style=getComputedStyle(n);return{box:r.toJSON(),background:style.backgroundColor,image:style.backgroundImage,ink:getComputedStyle(n.querySelector('b')).color,muted:getComputedStyle(n.querySelector('small')).color,under:[...document.querySelectorAll('.p0-srow')].filter(s=>{const b=s.getBoundingClientRect();return b.top<r.bottom&&b.bottom>r.top;}).map(s=>s.dataset.dropId)};});
  assert.ok(geometry.under.length>0,'Actual old section rows must lie directly under the toolbar');assert.match(geometry.background,/^rgb\(/,'Toolbar base must be opaque');
  await page.screenshot({path:path.join(out,`repair-sticky-${width}-${theme}.png`)});
  // Exclude the intentionally rounded outer corners from the opaque interior.
  const b=geometry.box,clip={x:b.x+16,y:b.y+16,width:b.width-32,height:b.height-32},visible=await page.screenshot({clip});
  const hidden=await page.addStyleTag({content:'.p0-tree { visibility: hidden !important; }'});const withoutRows=await page.screenshot({clip});await hidden.evaluate(n=>n.remove());
  fs.writeFileSync(path.join(out,`repair-toolbar-without-rows-${width}-${theme}.png`),withoutRows);
  assert.ok(visible.equals(withoutRows),'Old row foreground must have no effect on toolbar interior pixels');
  fs.writeFileSync(path.join(out,`repair-toolbar-${width}-${theme}.png`),visible);
  await handle().focus();await page.keyboard.press('Enter');await page.keyboard.press('End');assert.equal(await handle().getAttribute('aria-pressed'),'true');
  const resized=width===390?1440:390;await page.setViewportSize({width:resized,height:resized===390?844:900});
  await page.waitForFunction(()=>{const bar=document.querySelector('.book-reorder-bar');return Math.abs(parseFloat(getComputedStyle(document.querySelector('.book-page')).getPropertyValue('--reorder-bar-height'))-bar.getBoundingClientRect().height)<.5;});
  await page.keyboard.press('ArrowUp');await page.keyboard.press('End');
  const focus=await handle().evaluate(n=>{const b=n.getBoundingClientRect(),chapter=n.closest('[data-chapter-block]').querySelector('.p0-chapter').getBoundingClientRect();return{box:b.toJSON(),chapter:chapter.toJSON(),focused:document.activeElement===n,pressed:n.getAttribute('aria-pressed'),hit:n.contains(document.elementFromPoint(b.x+b.width/2,b.y+b.height/2)),viewport:innerHeight};});
  assert.ok(focus.focused&&focus.pressed==='true'&&focus.hit&&focus.box.top>=focus.chapter.bottom&&focus.box.bottom<=focus.viewport,JSON.stringify(focus));await page.keyboard.press('Escape');records.push({theme,width,resized,geometry,identicalWithoutOldRows:true,focus});
 }
 fs.writeFileSync(path.join(out,'repair-toolbar-opacity-resize.json'),JSON.stringify(records,null,2));pass('opaque toolbar hides actual old rows in both themes/widths; active keyboard preview retains focus and hit target across resize');
};
