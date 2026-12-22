const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {out}=require('./tts-09-support.cjs');
async function bookmarkContrast(page,panel,width,theme,state='populated'){
 const result=await panel.evaluate(root=>{
  const canvas=document.createElement('canvas');canvas.width=canvas.height=1;const ctx=canvas.getContext('2d');
  const rgba=color=>{ctx.clearRect(0,0,1,1);ctx.fillStyle=color;ctx.fillRect(0,0,1,1);const p=[...ctx.getImageData(0,0,1,1).data];return[p[0],p[1],p[2],p[3]/255];};
  const over=(a,b)=>{const alpha=a[3]+b[3]*(1-a[3]);return [...a.slice(0,3).map((v,i)=>(v*a[3]+b[i]*b[3]*(1-a[3]))/alpha),alpha];};
  const lum=c=>c.slice(0,3).map(v=>v/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4).reduce((n,v,i)=>n+v*[.2126,.7152,.0722][i],0);
  const ratio=(a,b)=>{const v=[lum(a),lum(b)].sort((a,b)=>b-a);return(v[0]+.05)/(v[1]+.05);};
  const results=[];
  for(const selector of ['li.on .section-bookmarks-excerpt','li.on time','.section-bookmarks-meta .old','.section-bookmarks-feedback','.section-bookmarks-all','.section-bookmarks-add']){
   const node=root.querySelector(selector);if(!node||!node.getClientRects().length)continue;
   const chain=[];for(let n=node;n;n=n.parentElement)chain.push(n);
   let bg=[255,255,255,1];const layers=[];
   for(const n of chain.reverse()){const s=getComputedStyle(n);bg=over(rgba(s.backgroundColor),bg);layers.push({tag:n.tagName,class:n.className,background:s.backgroundColor,image:s.backgroundImage,opacity:s.opacity});}
   const s=getComputedStyle(node),foreground=over(rgba(s.color),bg);results.push({selector,color:s.color,foreground,background:bg,ratio:ratio(foreground,bg),layers});
  }
  const focused=root.querySelector(':focus-visible');
  if(focused){const s=getComputedStyle(focused),chain=[];for(let n=focused.parentElement;n;n=n.parentElement)chain.push(n);let bg=[255,255,255,1];for(const n of chain.reverse())bg=over(rgba(getComputedStyle(n).backgroundColor),bg);const outline=over(rgba(s.outlineColor),bg);results.push({selector:'focus outline',color:s.outlineColor,style:s.outlineStyle,width:s.outlineWidth,background:bg,ratio:ratio(outline,bg)});}
  return {results,hasAmbient:!!document.querySelector('.p0-ambient'),documentOverflow:document.documentElement.scrollWidth>innerWidth,panelOverflow:root.scrollWidth>root.clientWidth};
 });
 fs.writeFileSync(path.join(out,`contrast-${width}-${theme}-${state}.json`),JSON.stringify(result,null,2));
 if(state==='populated'||state==='alert-keyboard')assert.ok(result.results.some(item=>item.selector==='focus outline'));assert.equal(result.documentOverflow,false);assert.equal(result.panelOverflow,false);
 for(const item of result.results){if(item.selector==='focus outline')assert.notEqual(item.style,'none');assert.ok(item.ratio>=4.5,`${width}/${theme}/${item.selector}: ${item.ratio}`);assert.ok(!item.layers?.some(l=>l.image!=='none'),`Background image needs raster verification: ${item.selector}`);}
 return result;
}
module.exports={bookmarkContrast};
