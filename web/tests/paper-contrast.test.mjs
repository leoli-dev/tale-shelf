import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {backgrounds,paper} from '../src/features/reading/paper.ts';

const css = readFileSync(new URL('../src/theme/tokens.css',import.meta.url),'utf8');
function palette(style,dark,source=css) {
  const tokens = new Map();
  for (const [,selector,body] of source.matchAll(/([^{}]+)\{([^{}]+)\}/g)) {
    if (selector.trim()!==':root' && !selector.includes(style)) continue;
    if (!dark && selector.includes('data-theme="dark"')) continue;
    for (const [,name,value] of body.matchAll(/(--[\w-]+):\s*([^;]+);/g)) tokens.set(name,value);
  }
  return function resolve(value) {
    assert.ok(value,'missing color declaration');
    if(value.startsWith('var('))return resolve(tokens.get(value.slice(4,-1)));
    assert.match(value,/^#(?:[\da-f]{3}|[\da-f]{6}|[\da-f]{8})$/i);
    const digits=value.length===4?value.slice(1).split('').map(c=>c+c).join(''):value.slice(1);
    return digits.match(/../g).map(c=>parseInt(c,16));
  };
}
function luminance(rgb) {
  assert.equal(rgb.length,3,'composite translucent colors before checking contrast');
  return rgb.map(channel=>channel/255)
    .map(n=>n<=0.04045?n/12.92:((n+0.055)/1.055)**2.4)
    .reduce((sum,n,i)=>sum+n*[0.2126,0.7152,0.0722][i],0);
}
function ratio(a,b) {
  const x=luminance(a),y=luminance(b);
  return (Math.max(x,y)+0.05)/(Math.min(x,y)+0.05);
}
test('96 paper and ink combinations meet 7:1 and keep bookmark, selection and read-along text legible',()=>{
  let count=0;
  for(const style of ['reading-room','orbit-glass'])for(const dark of [false,true]){
    const resolve=palette(style,dark);
    for(const reader_background of ['theme','white','ivory','yellow','blue','green']){
      const night=dark&&reader_background==='theme';
      const cues=palette(style,night);
      const word=cues('var(--read-along-word-bg)');
      assert.ok(ratio(word,cues('var(--read-along-word-ink)'))>=4.5);
      for(const reader_text of ['theme','ink','brown','slate']){
        const prefs={style,reader_background,reader_text};
        const page=paper(prefs,dark);
        const bg=resolve(page.variables['--paper']),ink=resolve(page.variables['--paper-text']);
        const context=JSON.stringify({prefs,dark,bg,ink});
        assert.equal(page.dark,night);
        if(reader_text==='theme')assert.deepEqual(ink,cues('var(--reading)'));
        assert.deepEqual(resolve(page.background(reader_background)),bg);
        assert.deepEqual(resolve(page.text(reader_text)),ink);
        assert.ok(ratio(bg,ink)>=7,context);
        // Stronger than either the 9–13% paragraph cue or the bookmark flash alone.
        const highlight=bg.map((n,i)=>n*0.8+word[i]*0.2);
        assert.ok(ratio(highlight,ink)>=4.5,context);
        assert.ok(ratio(bg,word)>=3,context);
        count++;
      }
    }
  }
  assert.equal(count,96);
});

const section=readFileSync(new URL('../src/pages/section/SectionPage.css',import.meta.url),'utf8');
const dock=readFileSync(new URL('../src/features/player/PlayerDock.css',import.meta.url),'utf8');
const full=readFileSync(new URL('../src/features/player/PlayerFull.css',import.meta.url),'utf8');
const sidebar=readFileSync(new URL('../src/ui/AppSidebar.css',import.meta.url),'utf8');
const settingsCss=readFileSync(new URL('../src/features/reading/ReaderSettings.css',import.meta.url),'utf8');
const fixed='.section-column[data-paper]:not([data-paper="theme"])';
const fixedPaper=':is(.section-column,.reader-settings-preview)[data-paper]:not([data-paper="theme"])';
const orbit=':where(html[data-site-style="orbit-glass"]) ';
const darkOrbit=':where(html[data-site-style="orbit-glass"][data-theme="dark"]) ';
const darkOverPaper=darkOrbit+'body:has('+fixedPaper+') ';
const glassBlocks=/^@supports \(backdrop-filter: blur\(1px\)\) \{\s*@media not \(prefers-reduced-transparency: reduce\) \{[\s\S]*?^}/gm;
function rules(source){
  return [...source.replace(/\/\*[\s\S]*?\*\//g,'').matchAll(/([^{}]+)\{([^{}]+)\}/g)].map(([,selector,body])=>({
    selector:selector.replace(/\s+/g,' ').trim(),
    declarations:Object.fromEntries([...body.matchAll(/([\w-]+):\s*([^;}]+)/g)].map(([,prop,value])=>[prop,value.trim()])),
  }));
}
function assertPaperProtectionSelector(selector,targets){
  assert.ok(selector.startsWith(darkOverPaper),'fixed paper protection must use the shared dark Orbit detector: '+selector);
  assert.ok(selector.includes('[data-site-style="orbit-glass"][data-theme="dark"]'),selector);
  assert.match(selector,/body:has\(/);
  assert.ok(selector.includes('.section-column'),'fixed paper protection must cover the reader column: '+selector);
  assert.ok(selector.includes('.reader-settings-preview'),'fixed paper protection must cover the settings preview: '+selector);
  assert.match(selector,/\[data-paper\]:not\(\[data-paper="theme"\]\)/);
  for(const target of targets)assert.ok(selector.includes(target),'fixed paper protection must target '+target+': '+selector);
}
// Match individual selector arms, keeping the comma-separated lists inside :is().
function declarations(source,matches){
  const result={};
  const rules=source.replace(/\/\*[\s\S]*?\*\//g,'');
  for(const [,selectors,body] of rules.matchAll(/([^{}]+)\{([^{}]+)\}/g)){
    if(!selectors.split(/,\s*(?![^()]*\))/).some(s=>matches(s.trim())))continue;
    for(const [,prop,value] of body.matchAll(/([\w-]+):\s*([^;}]+)/g))result[prop]=value.trim();
  }
  return result;
}
function over([r,g,b,a=255],bg){
  return [r,g,b].map((v,i)=>Math.round((v*a+bg[i]*(255-a))/255));
}
function fixedPages(style,dark,check){
  const resolve=palette(style,dark);
  for(const reader_background of Object.keys(backgrounds).filter(b=>b!=='theme')){
    for(const reader_text of ['theme','ink','brown','slate']){
      const prefs={style,reader_background,reader_text};
      const page=paper(prefs,dark);
      check(resolve(page.variables['--paper']),JSON.stringify({...prefs,dark}));
    }
  }
}
for(const parent of ['.rl-status','.section-audio-main']){
  test(parent+' secondary retry has opaque, legible normal, hover and focus colors on fixed paper',()=>{
    for(const state of ['',':hover',':focus-visible']){
      const button=declarations(section,s=>s.startsWith(fixed+' > .section-main > ') &&
        s.includes(parent) && s.includes('> .ts-secondary') &&
        (s.endsWith('.ts-secondary') || (state && s.includes(state))));
      for(const style of ['reading-room','orbit-glass'])for(const dark of [false,true]){
        const resolve=palette(style,dark);
        const surface=resolve(button.background),ink=resolve(button.color);
        assert.equal(surface.length,3);
        fixedPages(style,dark,(bg,context)=>{
          assert.ok(ratio(over(surface,bg),ink)>=4.5,context+state);
        });
      }
    }
  });
}

test('dark Orbit player and mobile dock keep readable labels over every fixed paper, including a hovered title',()=>{
  const player=selector=>declarations(dock,s=>s===orbit+selector);
  const glassSource=(dock.match(glassBlocks)??[]).join('\n');
  const surfaceRule=rules(glassSource).find(rule=>rule.declarations['--player-surface']==='var(--glass-player-on-paper)');
  assert.ok(surfaceRule,'dark Orbit over fixed paper sets a dedicated player surface inside the glass block');
  assertPaperProtectionSelector(surfaceRule.selector,['.p0-player','.mobile-dock']);
  const resolve=palette('orbit-glass',true);
  const glass=resolve(surfaceRule.declarations['--player-surface']);
  const fallback=declarations(css.replace(glassBlocks,''),s=>s===':root'+orbit.trim());
  const opaque=resolve(fallback['--player-surface']);
  assert.equal(fallback['--player-filter'],'none');
  assert.equal(opaque.length,3);
  const subtitle=resolve(player('.p0-capsule .title small').color);
  const clock=resolve(player('.player-timeline>span').color);
  const hover=resolve(player('.p0-capsule a.title:hover').background);
  const mini=player('.p0-player .player-float');
  for(const surface of [player('.p0-capsule'),mini,player('.p0-notice')]){
    assert.equal(surface.background,'var(--player-surface)');
  }
  const mobileDock=declarations(sidebar,s=>s.endsWith('.mobile-dock'));
  const mobileNav=declarations(sidebar,s=>s.includes('.mobile-dock>a')||s.includes('.mobile-dock>button'));
  const mobileActive=declarations(sidebar,s=>s.includes('.mobile-dock :is([aria-current],.active)'));
  assert.equal(mobileDock.background,'var(--player-surface)');
  assert.equal(mobileNav.color,'var(--ink-2)');
  assert.equal(mobileActive.color,'var(--ink)');
  // White bounds every channel even after backdrop blur and saturation.
  fixedPages('orbit-glass',true,(bg,context)=>{
    for(const layer of [glass,opaque]){
      const surface=over(layer,bg);
      assert.ok(ratio(surface,subtitle)>=4.5,context+' subtitle');
      assert.ok(ratio(over(hover,surface),subtitle)>=4.5,context+' hover');
      assert.ok(ratio(surface,clock)>=4.5,context+' time');
      assert.ok(ratio(surface,resolve(mini.color))>=4.5,context+' minimized');
      assert.ok(ratio(surface,resolve(mobileNav.color))>=4.5,context+' mobile nav');
      assert.ok(ratio(surface,resolve(mobileActive.color))>=4.5,context+' mobile nav active');
    }
  });
});

test('expanded player subtitle and times remain legible even at the extremes of both gradients',()=>{
  const resolve=palette('orbit-glass',true);
  const sheet=declarations(full,s=>s===orbit+'.player-full.ts-sheet[open]');
  assert.match(sheet.background,/var\(--haze\).*var\(--flare\).*var\(--ground\)$/s);
  const flareRule=rules(full).find(rule=>rule.declarations['--flare']==='var(--accent-tint)');
  assert.ok(flareRule,'expanded player guards its lower glow over fixed paper');
  assertPaperProtectionSelector(flareRule.selector,['.player-full']);
  const ground=resolve('var(--ground)');
  const flare=resolve(flareRule.declarations['--flare']);
  const haze=resolve('var(--haze)');
  const subtitle=resolve(declarations(full,s=>s===orbit+'.player-full-title p').color);
  const clock=resolve(declarations(dock,s=>s===orbit+'.player-timeline>span').color);
  for(const base of [ground,over(flare,ground)]){
    for(const bg of [base,over(haze,base)]){
      assert.ok(ratio(bg,subtitle)>=4.5);
      assert.ok(ratio(bg,clock)>=4.5);
    }
  }
});

test('Orbit dark sync status stays readable under the sticky header above fixed paper',()=>{
  const statusRule=rules(settingsCss).find(rule=>rule.declarations.color==='var(--ink)' &&
    rule.selector.includes('.reader-settings-status'));
  assert.ok(statusRule,'settings sync status switches to clear ink text');
  assertPaperProtectionSelector(statusRule.selector,['.p0-header','.reader-settings-status']);
  const glassTokens=palette('orbit-glass',true);
  const opaqueTokens=palette('orbit-glass',true,css.replace(glassBlocks,''));
  const fallback=declarations(css.replace(glassBlocks,''),s=>s===':root'+orbit.trim());
  assert.equal(fallback['--header-filter'],'none');
  const headerGlass=glassTokens('var(--header-surface)');
  const headerOpaque=opaqueTokens('var(--header-surface)');
  assert.equal(headerOpaque.length,3);
  const ink=glassTokens(statusRule.declarations.color);
  fixedPages('orbit-glass',true,(bg,context)=>{
    for(const layer of [headerGlass,headerOpaque]){
      assert.ok(ratio(over(layer,bg),ink)>=4.5,context+' header status');
    }
  });
});
