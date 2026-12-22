/* Run in the pinned Thorium image. Manifest: [{name,design,url,viewport,theme,
   actual?,storageState?}]. References remain external; output goes to EVIDENCE_DIR. */
const fs=require('node:fs');
const path=require('node:path');
const {execFileSync}=require('node:child_process');
const executablePath=process.env.THORIUM_PATH||'/usr/bin/thorium-browser';
async function compare(browser,manifest){
 const out=process.env.EVIDENCE_DIR;if(!out)throw Error('EVIDENCE_DIR required');fs.mkdirSync(out,{recursive:true});
 for(const entry of manifest){
  if(!/^[\w-]+$/.test(entry.name))throw Error('Invalid comparison name');
  const context=await browser.newContext({viewport:entry.viewport,deviceScaleFactor:2,colorScheme:entry.theme||'dark',ignoreHTTPSErrors:true,storageState:entry.storageState});
  const page=await context.newPage();let actual;
  if(entry.actual)actual=fs.readFileSync(entry.actual);else{await page.goto(entry.url);await page.evaluate(()=>document.fonts.ready);actual=await page.screenshot({fullPage:true});fs.writeFileSync(path.join(out,entry.name+'-actual.png'),actual);}
  const design=fs.readFileSync(entry.design);
  await page.setContent('<html><body style="margin:0;background:white"><div id="caption"></div><main id="pair" style="display:flex;align-items:flex-start"><img id="design"><img id="actual"></main></body></html>');
  if(entry.caption)await page.evaluate(caption=>{const label=document.querySelector('#caption');label.textContent=caption;Object.assign(label.style,{padding:'4px 8px',font:'14px/24px sans-serif',color:'black',background:'white',boxSizing:'border-box',overflowWrap:'anywhere'});},entry.caption);
  await page.evaluate(({design,actual,width,scoped})=>{document.querySelector('#design').src='data:image/png;base64,'+design;document.querySelector('#actual').src='data:image/png;base64,'+actual;for(const img of document.images){img.style.width=scoped?'auto':width+'px';img.style.height='auto';if(scoped)img.style.maxWidth='none';}},{design:design.toString('base64'),actual:actual.toString('base64'),width:entry.viewport.width,scoped:entry.scoped});
  // Older references are 1x; P0 references and implementation captures are 2x.
  // Normalize both to the requested CSS viewport before producing a 2x pair.
  const size=await page.evaluate(async({width,scoped})=>{const imgs=[...document.images];await Promise.all(imgs.map(img=>img.decode()));if(scoped){for(const img of imgs)img.style.width=img.naturalWidth/2+'px';return{width:Math.ceil(imgs.reduce((n,img)=>n+img.naturalWidth/2,0)),height:Math.ceil(Math.max(...imgs.map(img=>img.naturalHeight/2)))}}return{width:width*2,height:Math.ceil(Math.max(...imgs.map(img=>width*img.naturalHeight/img.naturalWidth)))};},{width:entry.viewport.width,scoped:entry.scoped});
  await page.setViewportSize(size);const layout=await page.evaluate(()=>{const caption=document.querySelector('#caption').getBoundingClientRect(),pair=document.querySelector('#pair').getBoundingClientRect();return{captionBottom:caption.bottom,pairTop:pair.top,captionHeight:caption.height};});if(layout.pairTop<layout.captionBottom)throw Error('Comparison caption overlaps raw captures');await page.setViewportSize({width:size.width,height:size.height+Math.ceil(layout.captionHeight)});await page.screenshot({path:path.join(out,entry.name+'-compare.png'),fullPage:true});fs.writeFileSync(path.join(out,entry.name+'-compare-layout.json'),JSON.stringify(layout,null,2));await context.close();
 }
}
// Pair existing captures without opening a second browser. This lets ego-lite
// captures use the same reference manifest and FE-00 evidence filenames.
function compareImages(manifest){
 const out=process.env.EVIDENCE_DIR;if(!out)throw Error('EVIDENCE_DIR required');fs.mkdirSync(out,{recursive:true});
 const dimensions=file=>JSON.parse(execFileSync('ffprobe',['-v','error','-select_streams','v:0','-show_entries','stream=width,height','-of','json',file],{encoding:'utf8'})).streams[0];
 for(const entry of manifest){
  if(!/^[\w-]+$/.test(entry.name)||!entry.actual)throw Error('Existing capture and safe name required');
  const width=entry.viewport.width*2,d=dimensions(entry.design),a=dimensions(entry.actual);
  const height=Math.max(Math.round(width*d.height/d.width),Math.round(width*a.height/a.width));
  const filter=`[0:v]scale=${width}:-1,pad=${width}:${height}:0:0[design];[1:v]scale=${width}:-1,pad=${width}:${height}:0:0[actual];[design][actual]hstack=inputs=2`;
  execFileSync('ffmpeg',['-v','error','-y','-i',entry.design,'-i',entry.actual,'-filter_complex',filter,'-frames:v','1',path.join(out,entry.name+'-compare.png')]);
  fs.writeFileSync(path.join(out,entry.name+'-compare-layout.json'),JSON.stringify({width:width*2,height,design:entry.design,actual:entry.actual,renderer:'existing captures; FFmpeg, no browser'},null,2));
 }
}
module.exports={compare,compareImages,executablePath};
if(require.main===module)(async()=>{if(process.argv[2]==='--images-only'){compareImages(JSON.parse(fs.readFileSync(process.argv[3],'utf8')));return;}const {chromium}=require('playwright-core');const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});try{await compare(browser,JSON.parse(fs.readFileSync(process.argv[2],'utf8')));}finally{await browser.close();}})().catch(error=>{console.error(error.message);process.exit(1);});
