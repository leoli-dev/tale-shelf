const assert=require('node:assert/strict');
module.exports=async(page,expected,full=false)=>{
 const rows=await page.locator('.workspace-diff-content').evaluate(n=>[...n.children].filter(n=>n.matches('.diff-paragraph,.diff-fold')).map(n=>n.matches('details')?{fold:Number(n.querySelector('summary').textContent.match(/\d+/)[0])}:{kind:n.matches('.removed')?'removed':n.matches('.added')?'added':'unchanged',number:Number(n.querySelector('.diff-index').textContent.match(/\d+/)[0]),text:n.querySelector('.diff-text').textContent}));
 assert.deepEqual(rows,full?expected.full:expected.rows,'Independent paragraph positions/content/fold counts');
 if(!full)assert.deepEqual(await page.locator('.diff-fold').evaluateAll(nodes=>nodes.map(n=>n.querySelectorAll('.diff-paragraph').length)),expected.rows.filter(r=>'fold'in r).map(r=>r.fold),'Fold count includes every rendered blank/trailing paragraph');
 assert.equal(await page.locator('.diff-summary').innerText(),`${expected.changed} 段有改动，改后共 ${Array.from(expected.after).length.toLocaleString()} 字。`);
 return rows;
};
