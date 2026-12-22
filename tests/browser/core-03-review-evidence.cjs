const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),crypto=require('node:crypto');
const root='/source';
async function measure(page){return page.evaluate(()=>{
 const main=document.querySelector('.p0-main'),card=[...document.querySelectorAll('.p0-card')].find(n=>n.querySelector('h2')?.textContent==='需要处理');if(!card)return null;const origin=main.getBoundingClientRect(),result={};
 const add=(key,node)=>{if(!node)return;const r=node.getBoundingClientRect(),s=getComputedStyle(node);result[key]={x:r.x-origin.x,y:r.y-origin.y,width:r.width,height:r.height,font:s.font,lineHeight:s.lineHeight,grid:s.gridTemplateColumns,disabled:node.matches(':disabled')||node.getAttribute('aria-disabled')==='true',text:node.textContent};};
 add('needs-card',card);add('heading',card.querySelector('h2'));add('description',card.querySelector('p'));
 [...card.querySelectorAll('ol>li')].forEach((li,i)=>{add(`row-${i}`,li.querySelector('.p0-irow'));add(`title-${i}`,li.querySelector('.p0-irow>.serif'));add(`reason-${i}`,li.querySelector('.p0-stat'));add(`retry-${i}`,li.querySelector('.p0-irow>button'));[...li.querySelectorAll('[role=radio]')].forEach((n,j)=>add(`choice-${i}-${j}`,n));});return result;
 });}
async function fontState(page){return page.evaluate(async()=>{
 const samples=['bbbb Latin','合成章编码'];const loads=[];for(const sample of samples){const loaded=await document.fonts.load('14px "Noto Serif SC"',sample);loads.push({sample,count:loaded.length,ready:document.fonts.check('14px "Noto Serif SC"',sample)});}await document.fonts.ready;
 return{loads,faces:[...document.fonts].filter(f=>f.family.includes('Noto Serif SC')&&f.status==='loaded').map(f=>({family:f.family,status:f.status,weight:f.weight,unicodeRange:f.unicodeRange})),resources:performance.getEntriesByType('resource').filter(r=>r.name.includes('/fonts/noto-serif-sc/')).map(r=>r.name)};
 });}
async function adaptFonts(ref){const assets=new Set();await ref.route('**/fonts/noto-serif-sc/*.woff2',async route=>{const name=path.basename(new URL(route.request().url()).pathname);assets.add(name);await route.fulfill({path:path.join(root,'web/public/fonts/noto-serif-sc',name),contentType:'font/woff2'});});await ref.addStyleTag({content:fs.readFileSync(path.join(root,'web/src/theme/noto-serif-sc.css'),'utf8')});return assets;}
async function verify({page,ref,name,out,rawOriginal,rawFixture,assets,actualPath,referencePath}){
 const actual=await measure(page),reference=await measure(ref),actualFonts=await fontState(page),referenceFonts=await fontState(ref);const crop=p=>{const b=fs.readFileSync(p);return{width:b.readUInt32BE(16),height:b.readUInt32BE(20)};};const crops={actual:crop(actualPath),reference:crop(referencePath)},differences={};
 for(const [key,a]of Object.entries(actual)){const b=reference[key];assert.ok(b,`${name} missing anchor ${key}`);differences[key]=Object.fromEntries(['x','y','width','height'].map(k=>[k,Math.abs(a[k]-b[k])]));}
 const fonts={actual:actualFonts,derived:referenceFonts,assets:[...assets].sort().map(file=>({file,sha256:crypto.createHash('sha256').update(fs.readFileSync(path.join(root,'web/public/fonts/noto-serif-sc',file))).digest('hex')})),cssSha256:crypto.createHash('sha256').update(fs.readFileSync(path.join(root,'web/src/theme/noto-serif-sc.css'))).digest('hex')};
 const result={name,rawOriginal,rawFixture,actual,reference,differences,crops,fonts,adaptation:'Approved reference-only shipped local Noto Serif SC faces under identical locked --serif stack; genuine control states and previously approved responsive issue layout; no geometry compensation'};fs.writeFileSync(path.join(out,`${name}-measurements.json`),JSON.stringify(result,null,2));
 for(const state of [actualFonts,referenceFonts]){assert.ok(state.faces.length>0,`${name}: loaded serif faces`);assert.ok(state.loads.every(s=>s.count>0&&s.ready),`${name}: Latin/CJK font readiness`);}
 for(const [key,ds]of Object.entries(differences)){for(const [dimension,d]of Object.entries(ds))assert.ok(d<=2,`${name} ${key} ${dimension}: ${d}px`);if(/^(choice|retry)-/.test(key))assert.equal(actual[key].disabled,reference[key].disabled,`${name} ${key}: enabled state`);}
 for(const dimension of ['width','height'])assert.ok(Math.abs(crops.actual[dimension]-crops.reference[dimension])/2<=2,`${name}: gross crop ${dimension}`);
 return result;
}
module.exports={measure,fontState,adaptFonts,verify};
