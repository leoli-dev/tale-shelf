const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {chromium}=require('playwright-core');
const {executablePath}=require('./design-compare.cjs');
const {login,origin,out}=require('./tts-09-support.cjs');
const WIDTH=320,HEIGHT=568;
// User administration and reference voices must survive the narrowest
// supported viewport. Measure real layout: no horizontal document overflow
// and no element poking outside the viewport, except inside intentional
// inner scrollers.
(async()=>{
 const browser=await chromium.launch({executablePath,args:['--no-sandbox','--disable-dev-shm-usage']});
 const context=await browser.newContext({viewport:{width:WIDTH,height:HEIGHT},deviceScaleFactor:2,hasTouch:true,ignoreHTTPSErrors:true,colorScheme:'light'});
 const page=await context.newPage(),checks=[];
 const save=()=>fs.writeFileSync(path.join(out,'checks.json'),JSON.stringify({source:process.env.SOURCE_SHA,browser:browser.version(),checks},null,2));
 const log=(name,details={})=>{checks.push({name,details});console.log('PASS',name);save();};
 const measure=()=>page.evaluate(width=>{
  const doc=window.document;
  const scrollWidth=Math.max(doc.documentElement.scrollWidth,doc.body?doc.body.scrollWidth:0);
  const offenders=[];
  for(const el of doc.querySelectorAll('body *')){
   const style=window.getComputedStyle(el);
   if(style.display==='none'||style.visibility==='hidden')continue;
   const rect=el.getBoundingClientRect();
   if(rect.width===0&&rect.height===0)continue;
   // Wider-than-viewport content inside an intentional horizontal scroller
   // is by design (e.g. wrapped code blocks); only stray overflow counts.
   let scroller=el.parentElement,internal=false;
   while(scroller&&scroller!==doc.body){
    const own=window.getComputedStyle(scroller);
    if(/auto|scroll/.test(own.overflowX)){internal=true;break;}
    scroller=scroller.parentElement;
   }
   if(internal)continue;
   if(rect.right>width+1||rect.left<-1)offenders.push({tag:el.tagName,cls:String(el.className).slice(0,80),left:Math.round(rect.left),right:Math.round(rect.right)});
  }
  return {scrollWidth,innerWidth:window.innerWidth,offenders:offenders.slice(0,20)};
 },WIDTH);
 try{
  await login(page);
  // The login helper does not await the redirect; settle the session first.
  await page.locator('.library-toolbar').waitFor();
  for(const [route,label,ready] of [
   ['/admin/users','User administration',async()=>{await page.locator('.users [role="list"]').waitFor();}],
   ['/voices','Reference voices',async()=>{await page.locator('.voices-page').waitFor();}],
  ]){
   await page.setViewportSize({width:WIDTH,height:HEIGHT});
   await page.goto(`${origin}${route}`);
   try{
    await ready();
   }catch(error){
    fs.writeFileSync(path.join(out,`${route.replaceAll('/','_') || 'root'}-failure.txt`),`url=${page.url()}\n${await page.locator('body').innerText().catch(()=> '')}\n`);
    await page.screenshot({path:path.join(out,`${route.replaceAll('/','_') || 'root'}-failure.png`),fullPage:true}).catch(()=>{});
    throw error;
   }
   // Let the first data loads settle before measuring.
   await page.waitForTimeout(800);
   const measured=await measure();
   assert.ok(measured.scrollWidth<=WIDTH+1,JSON.stringify({route,...measured}));
   assert.deepEqual(measured.offenders,[],`${route} keeps every element inside the 320px viewport`);
   log(`${label} fits 320x${HEIGHT}`,{route,scrollWidth:measured.scrollWidth});
  }
  fs.writeFileSync(path.join(out,'report.md'),`320 像素窄屏检查通过。/admin/users 和 /voices 页面均无横向溢出。除设计内的局部滚动区外，所有元素都位于 ${WIDTH}×${HEIGHT} 窗口内。本次检查使用隔离测试环境，无宿主机端口映射。\n`);
 }finally{await browser.close();}
})().catch(error=>{console.error(error);process.exit(1);});