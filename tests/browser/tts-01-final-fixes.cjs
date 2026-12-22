const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
module.exports=async({page,api,origin,out,width,checks,p,models})=>{
 const url=origin+`/admin/providers/${p.id}`,observations=[];
 // The removed native default select is replaced by the actual preset voice radiogroup.
 for(const length of [110,200]){
  const name='M'.repeat(length);await api(page,'PATCH',`/admin/tts/models/${models[0].id}`,{display_name:name});await page.goto(url);await page.locator('.preset-list').waitFor();
  await page.locator('.preset-list').getByRole('button',{name:'新建预设',exact:true}).click();const dialog=page.getByRole('dialog');
  for(const w of [320,390,768,1440]){
   await page.setViewportSize({width:w,height:w===390?844:900});await dialog.getByRole('radio').first().waitFor();
   const bounds=await dialog.evaluate(n=>({document:document.documentElement.scrollWidth,viewport:innerWidth,dialog:n.getBoundingClientRect().toJSON(),controls:[...n.querySelectorAll('input,select')].map(x=>({width:x.getBoundingClientRect().width,scroll:x.scrollWidth}))}));
   assert.ok(bounds.document<=bounds.viewport);assert.ok(bounds.dialog.left>=0&&bounds.dialog.right<=bounds.viewport+1);observations.push({length,width:w,...bounds});
   const radios=dialog.getByRole('radio');await radios.first().focus();await page.keyboard.press('Enter');assert.equal(await radios.first().getAttribute('aria-checked'),'true');
  }
  await page.keyboard.press('Escape');
 }
 for(const [i,m]of models.entries())await api(page,'PATCH',`/admin/tts/models/${m.id}`,{display_name:i?'fake-slow':'fake-fast',sort_order:i});
 await page.setViewportSize({width,height:width===390?844:900});await page.goto(origin+'/admin/providers');fs.writeFileSync(path.join(out,`final-fixes-${width}.json`),JSON.stringify(observations,null,2));checks.push(`${width}: long model inspection names retain four-width no-overflow and native keyboard preset voice selection`);
};
