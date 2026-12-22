const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
module.exports=async({browser,page,evidence,out,width,checks})=>{
 const original=page.viewportSize(),field=page.getByRole('dialog').getByLabel('语速',{exact:true}),slider=page.getByRole('slider',{name:'语速滑块',exact:true});
 const offsets=[];
 for(const w of [320,390,768,1440]){
  await page.setViewportSize({width:w,height:w===390?844:900});await field.fill('1.30');assert.equal(await slider.inputValue(),'1.3');
  await slider.focus();await page.keyboard.press('ArrowRight');assert.equal(Number(await field.inputValue()),1.35);
  await page.keyboard.press('End');assert.equal(Number(await field.inputValue()),2);
  await page.keyboard.press('Home');assert.equal(Number(await field.inputValue()),0.5);
  await field.fill('0.49');assert.equal(await field.evaluate(n=>n.validity.rangeUnderflow),true);
  await field.fill('2.01');assert.equal(await field.evaluate(n=>n.validity.rangeOverflow),true);
  await field.fill('1.03');assert.equal(await field.evaluate(n=>n.validity.stepMismatch),true);
  await field.fill('1.25');assert.equal(await field.evaluate(n=>n.validity.valid),true);
  const geometry=await page.getByRole('dialog').locator('.p0-opt').evaluate(row=>{const f=row.querySelector('input[type=number]').getBoundingClientRect(),s=row.querySelector('input[type=range]').getBoundingClientRect(),r=row.getBoundingClientRect(),l=row.querySelector('label').getBoundingClientRect();return{row:{x:r.x,y:r.y,width:r.width,height:r.height},field:{x:f.x,y:f.y,width:f.width,height:f.height},slider:{x:s.x,y:s.y,width:s.width,height:s.height},label:{x:l.x,y:l.y,width:l.width,height:l.height},noOverlap:f.bottom<=s.top&&l.right<=f.left&&s.left>=0&&s.right<=innerWidth};});
  assert.ok(geometry.noOverlap);assert.ok(geometry.field.height>=44&&geometry.slider.height>=44);offsets.push({width:w,...geometry});
 }
 await page.setViewportSize(original);await field.fill('1.0');
 const context=await browser.newContext({viewport:original,deviceScaleFactor:2,colorScheme:'dark'}),ref=await context.newPage();await ref.goto('http://references:8000/p0-rebuild/generate.html');await ref.evaluate(()=>document.fonts.ready);
 const raw=path.join(out,`numeric-row-${width}-reference-raw.png`),design=path.join(out,`numeric-row-${width}-reference.png`),actual=path.join(out,`numeric-row-${width}-actual.png`);
 await ref.screenshot({path:raw,fullPage:true});await ref.locator('.p0-opt').first().screenshot({path:design});await page.getByRole('dialog').locator('.p0-opt').first().screenshot({path:actual});
 const reference=await ref.locator('.p0-opt').first().evaluate(row=>{const r=row.getBoundingClientRect(),s=row.querySelector('input').getBoundingClientRect(),v=row.querySelector('output').getBoundingClientRect();return{rowHeight:r.height,rowWidth:r.width,rangeHeight:s.height,valueHeight:v.height};});
 const current=offsets.find(g=>g.width===width);
 evidence.pairs.push({name:`numeric-row-${width}-approved-adaptation`,design,actual,viewport:original,scoped:true,caption:'Approved TTS-01 adaptation: left raw 32px range/output; right 44px targets/editable field',ruling:'design-reference',referenceRaw:raw});
 fs.writeFileSync(path.join(out,`numeric-row-${width}-offsets.json`),JSON.stringify({ruling:'design-reference',matchingControlsTolerance:'2 CSS px checked separately in results.json',adaptation:{reference,actual:current,deltas:{rowHeight:current.row.height-reference.rowHeight,rowWidth:current.row.width-reference.rowWidth,rangeHeight:current.slider.height-reference.rangeHeight,valueHeight:current.field.height-reference.valueHeight}},geometry:offsets},null,2));
 await context.close();checks.push(`numeric field/slider keyboard sync, min/max/step and non-overlapping >=44px targets at 320/390/768/1440 (capture ${width})`);
};
