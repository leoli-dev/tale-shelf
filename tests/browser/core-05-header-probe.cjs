const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
module.exports=async(page,out)=>{
 const viewport=page.viewportSize();await page.setViewportSize({width:320,height:900});
 const snapshot=()=>page.evaluate(()=>{
  const header=document.querySelector('.p0-header'),tools=header.querySelector('.admin-header-actions'),body=document.querySelector('.p0-body'),style=getComputedStyle(tools);
  const buttons=[...header.querySelectorAll('button')].filter(n=>n.getClientRects().length&&getComputedStyle(n).visibility!=='hidden').map(n=>{const r=n.getBoundingClientRect();return{label:n.getAttribute('aria-label')||n.textContent,x:r.x,right:r.right,width:r.width,height:r.height};});
  return{viewport:innerWidth,preferenceTheme:document.documentElement.dataset.preferenceTheme,theme:document.documentElement.dataset.theme,font:getComputedStyle(body).fontSize,line:getComputedStyle(body).lineHeight,readerWidth:getComputedStyle(document.querySelector('.section-main')).maxWidth,readAlong:header.querySelector('[aria-label="跟读"]')?.getAttribute('aria-pressed'),playerAudio:document.querySelector('audio:not([data-preview-audio])')?.getAttribute('src'),bookmarks:document.querySelector('.p0-meta').textContent,tools:{maxWidth:style.maxWidth,flex:style.flex,width:tools.getBoundingClientRect().width},buttons,outside:buttons.filter(n=>n.x<-.5||n.right>innerWidth+.5)};
 });
 const repaired=await snapshot();
 // Reproduce the exact newly introduced selector on the same settled anchor.
 const regression=await page.addStyleTag({content:'.p0-header:has(.reader-settings-status) .admin-header-actions{flex:0 1 auto;max-width:calc(100% - 100px)}'});
 const introduced=await snapshot();await regression.evaluate(n=>n.remove());const restored=await snapshot();
 assert.deepEqual(repaired.outside,[]);assert.ok(introduced.outside.some(n=>n.label==='添加书签'));assert.ok(introduced.outside.some(n=>n.label==='阅读设置'));assert.deepEqual(restored.outside,[]);
 fs.writeFileSync(path.join(out,`anchor-header-diagnosis-${viewport.width}.json`),JSON.stringify({repaired,introduced,restored,classification:'Introduced Settings status selector matched the hidden Aa sheet; fixed by scoping to the Settings page.'},null,2));
 await page.setViewportSize(viewport);
};
