import {test} from 'node:test';
import assert from 'node:assert/strict';
import {PreferencesStore,defaults} from '../src/features/reading/preferences-store.ts';

const settle=async()=>{for(let i=0;i<10;i++)await Promise.resolve();};
function fixture(t,options){
 t.mock.timers.enable({apis:['setTimeout','Date']});
 const calls=[];
 const store=new PreferencesStore({requestWithMeta:(path,options={})=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))},options);
 t.after(()=>store.stop());store.start();
 const respond=(index,prefs=defaults,etag='"1"')=>calls[index].resolve({body:{...prefs},etag});
 return {store,calls,respond};
}
test('a continuous drag previews immediately and persists one partial payload after 300 ms, with two-second success',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0);await settle();
 for(let size=19;size<=28;size++){s.change({font_size:size});assert.equal(s.snapshot().prefs.font_size,size);t.mock.timers.tick(30);}
 assert.equal(c.length,1);t.mock.timers.tick(270);assert.equal(c.length,2);
 assert.deepEqual(JSON.parse(c[1].options.body),{font_size:28});assert.equal(c[1].options.headers['If-Match'],'"1"');
 respond(1,{...defaults,font_size:28},'"2"');await settle();assert.equal(s.snapshot().notice,'✓ 已保存');
 t.mock.timers.tick(1999);assert.equal(s.snapshot().notice,'✓ 已保存');t.mock.timers.tick(1);assert.equal(s.snapshot().notice,'');
});
test('held form writes serialize player edits, unrelated fields and reverts using the new ETag',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0);await settle();
 s.change({font_size:22});t.mock.timers.tick(300);assert.equal(c.length,2);
 s.change({font_size:18});s.change({font_family:'sans'});const player=s.savePlaybackRate(1.35);
 assert.equal(c.length,2);respond(1,{...defaults,font_size:22},'"2"');await settle();
 assert.equal(s.snapshot().prefs.font_size,18);assert.equal(s.snapshot().prefs.font_family,'sans');assert.equal(c.length,3);
 assert.equal(c[2].options.headers['If-Match'],'"2"');assert.deepEqual(JSON.parse(c[2].options.body),{font_size:18,font_family:'sans',playback_rate:1.35});
 respond(2,{...defaults,font_family:'sans',playback_rate:1.35},'"3"');await player;
 assert.equal(s.snapshot().prefs.playback_rate,1.35);
});
test('412 discards the conflicting draft and queued edits, fetches exact authoritative state and permits later edits',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0);await settle();s.change({theme:'dark'});t.mock.timers.tick(300);s.change({font_size:26});
 c[1].reject({status:412});await settle();assert.equal(c.length,3);assert.equal(c[2].options.method,undefined);
 const remote={...defaults,theme:'light',line_height:2.1,playback_rate:1.35};respond(2,remote,'"9"');await settle();
 assert.deepEqual(s.snapshot().prefs,remote);assert.equal(s.snapshot().notice,'设置已在别处修改，已更新为最新');
 t.mock.timers.tick(1000);assert.equal(c.length,3);s.change({font_family:'sans'});t.mock.timers.tick(300);
 assert.equal(c[3].options.headers['If-Match'],'"9"');assert.deepEqual(JSON.parse(c[3].options.body),{font_family:'sans'});respond(3,{...remote,font_family:'sans'},'"10"');await settle();
});
test('network failure retains all edits and retry really sends them, including changes made after the failure',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0);await settle();s.change({font_size:24});t.mock.timers.tick(300);s.change({theme:'dark'});c[1].reject(Error('offline'));await settle();
 assert.equal(s.snapshot().error,'offline');s.change({font_size:25});t.mock.timers.tick(1000);assert.equal(c.length,2);
 const retry=s.retry();assert.equal(c.length,3);assert.equal(c[2].options.method,undefined);respond(2);await settle();assert.deepEqual(JSON.parse(c[3].options.body),{font_size:25,theme:'dark'});
 respond(3,{...defaults,font_size:25,theme:'dark'},'"2"');await retry;assert.equal(s.snapshot().error,'');
});
test('initial and conflict read failures have genuine retry paths',async t=>{
 const {store:s,calls:c,respond}=fixture(t);c[0].reject(Error('offline'));await settle();const retry=s.retry();respond(1);await retry;
 s.change({theme:'dark'});t.mock.timers.tick(300);c[2].reject({status:412});await settle();c[3].reject(Error('read failed'));await settle();
 const fresh=s.retry();respond(4,{...defaults,font_size:21},'"8"');await fresh;assert.equal(s.snapshot().prefs.font_size,21);assert.equal(s.snapshot().error,'');assert.equal(s.snapshot().notice,'设置已在别处修改，已更新为最新');
});
test('pagehide flushes queued changes with keepalive and never overlaps a held write with a stale ETag',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0);await settle();s.change({theme:'dark'});s.pagehide();
 assert.equal(c[1].options.keepalive,true);s.change({font_size:25});s.pagehide();assert.equal(c.length,2);
 respond(1,{...defaults,theme:'dark'},'"2"');await settle();assert.equal(c.length,3);assert.equal(c[2].options.keepalive,true);assert.equal(c[2].options.headers['If-Match'],'"2"');
 respond(2,{...defaults,theme:'dark',font_size:25},'"3"');await settle();s.pageshow();
});
test('legacy off-preset rates are retained without a rate write when another preference changes',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0,{...defaults,playback_rate:1.35});await settle();t.mock.timers.tick(500);assert.equal(c.length,1);
 s.change({font_size:19});t.mock.timers.tick(300);assert.deepEqual(JSON.parse(c[1].options.body),{font_size:19});respond(1,{...defaults,font_size:19,playback_rate:1.35},'"2"');await settle();assert.equal(s.snapshot().prefs.playback_rate,1.35);
});
test('stopped actor reads, writes, queued timers and errors cannot alter a replacement actor',async t=>{
 const {store:old,calls:c,respond}=fixture(t);respond(0);await settle();old.change({font_size:28});t.mock.timers.tick(300);old.change({theme:'dark'});old.stop();
 const nextCalls=[];const next=new PreferencesStore({requestWithMeta:()=>new Promise(resolve=>nextCalls.push(resolve))});t.after(()=>next.stop());next.start();nextCalls[0]({body:{...defaults,font_size:16},etag:'"1"'});await settle();
 respond(1,{...defaults,font_size:28},'"2"');await settle();t.mock.timers.tick(3000);assert.equal(c.length,2);assert.deepEqual(next.snapshot().prefs,{...defaults,font_size:16});
 const late=new PreferencesStore({requestWithMeta:()=>Promise.reject(Error('late read'))});late.start();late.stop();await settle();assert.equal(next.snapshot().error,'');
});
test('an ambiguous committed response preserves a revert by reading before the retry no-op decision',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);s.change({font_size:18});c[1].reject(Error('response lost after commit'));await settle();
 const retry=s.retry();assert.equal(c.length,3);assert.equal(c[2].options.method,undefined);
 respond(2,{...defaults,font_size:22},'"2"');await settle();assert.equal(c.length,4);assert.equal(c[3].options.headers['If-Match'],'"2"');assert.deepEqual(JSON.parse(c[3].options.body),{font_size:18});respond(3,defaults,'"3"');await retry;assert.equal(s.snapshot().prefs.font_size,18);
});
test('an expired timer behind a flight still respects the latest quiet-period deadline',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);
 s.change({font_family:'sans'});t.mock.timers.tick(300);t.mock.timers.tick(290);s.change({font_size:23});respond(1,{...defaults,font_size:22},'"2"');await settle();assert.equal(c.length,2);
 t.mock.timers.tick(299);await settle();assert.equal(c.length,2);t.mock.timers.tick(1);await settle();assert.equal(c.length,3);assert.deepEqual(JSON.parse(c[2].options.body),{font_family:'sans',font_size:23});respond(2,{...defaults,font_family:'sans',font_size:23},'"3"');await settle();
});
const memory=()=>{const items=new Map();return {items,getItem:k=>items.get(k)??null,setItem:(k,v)=>items.set(k,v),removeItem:k=>items.delete(k)};};
test('a departed document recovers only its own account intent after the original request committed',async t=>{
 const storage=memory(),{store:s,calls:c,respond}=fixture(t,{actor:'alice',storage});respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);s.change({font_size:18,font_family:'sans'});s.pagehide();s.stop();
 assert.equal(storage.items.size,1);assert.deepEqual(Object.keys(JSON.parse([...storage.items.values()][0])).sort(),['attempted','base','etag','intent']);
 const calls=[],next=new PreferencesStore({requestWithMeta:(path,options={})=>new Promise(resolve=>calls.push({path,options,resolve}))},{actor:'alice',storage});t.after(()=>next.stop());next.start();calls[0].resolve({body:{...defaults,font_size:22},etag:'"2"'});await settle();assert.equal(next.snapshot().prefs.font_size,18);assert.equal(next.snapshot().prefs.font_family,'sans');t.mock.timers.tick(0);await settle();
 assert.equal(calls[1].options.headers['If-Match'],'"2"');assert.deepEqual(JSON.parse(calls[1].options.body),{font_size:18,font_family:'sans'});calls[1].resolve({body:{...defaults,font_family:'sans'},etag:'"3"'});await settle();assert.equal(storage.items.size,0);
 respond(1,{...defaults,font_size:22},'"2"');await settle();assert.equal(storage.items.size,0);assert.equal(next.snapshot().prefs.font_size,18);
});
test('an uncommitted departure replays against its original ETag and an unrelated authoritative change discards recovery',async t=>{
 const storage=memory(),{store:s,respond}=fixture(t,{actor:'alice',storage});respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);s.change({font_family:'sans'});s.pagehide();s.stop();
 const bobCalls=[],bob=new PreferencesStore({requestWithMeta:()=>new Promise(resolve=>bobCalls.push(resolve))},{actor:'bob',storage});t.after(()=>bob.stop());bob.start();bobCalls[0]({body:defaults,etag:'"1"'});await settle();t.mock.timers.tick(500);assert.equal(bobCalls.length,1);assert.deepEqual(bob.snapshot().prefs,defaults);assert.equal(storage.items.size,1);
 const calls=[],next=new PreferencesStore({requestWithMeta:(path,options={})=>new Promise((resolve,reject)=>calls.push({options,resolve,reject}))},{actor:'alice',storage});t.after(()=>next.stop());next.start();calls[0].resolve({body:defaults,etag:'"1"'});await settle();t.mock.timers.tick(0);await settle();assert.equal(calls[1].options.headers['If-Match'],'"1"');assert.deepEqual(JSON.parse(calls[1].options.body),{font_size:22,font_family:'sans'});
 // The original conditional request commits after this fresh read but before replay.
 calls[1].reject({status:412});await settle();calls[2].resolve({body:{...defaults,font_size:22},etag:'"2"'});await settle();t.mock.timers.tick(0);await settle();assert.deepEqual(JSON.parse(calls[3].options.body),{font_family:'sans'});calls[3].resolve({body:{...defaults,font_size:22,font_family:'sans'},etag:'"3"'});await settle();assert.equal(storage.items.size,0);
 next.change({font_size:24});t.mock.timers.tick(300);calls[4].reject(Error('unknown'));await settle();const retry=next.retry();calls[5].resolve({body:{...defaults,font_size:20,theme:'dark'},etag:'"7"'});await retry;assert.deepEqual(next.snapshot().prefs,{...defaults,font_size:20,theme:'dark'});assert.equal(next.snapshot().notice,'设置已在别处修改，已更新为最新');assert.equal(calls.length,6);
});
test('persisted pageshow fences a suspended document and reads the newer document state before resuming',async t=>{
 const storage=memory(),{store:s,calls:c,respond}=fixture(t,{actor:'alice',storage});respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);s.change({font_family:'sans'});s.pagehide();
 // A different document already completed this account's recovery and cleared it.
 storage.items.clear();const restored=new Event('pageshow');Object.defineProperty(restored,'persisted',{value:true});s.pageshow(restored);assert.equal(c.length,3);respond(2,{...defaults,font_size:24},'"3"');await settle();respond(1,{...defaults,font_size:22},'"2"');await settle();t.mock.timers.tick(1000);assert.equal(c.length,3);assert.deepEqual(s.snapshot().prefs,{...defaults,font_size:24});
});
test('a later matching peer version is a conflict rather than proof of the unknown committed write',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0,defaults,'"10"');await settle();s.change({font_size:22});t.mock.timers.tick(300);s.change({font_size:18});c[1].reject(Error('unknown commit'));await settle();const retry=s.retry();respond(2,{...defaults,font_size:22},'"13"');await settle();assert.equal(c.length,3);await retry;assert.equal(s.snapshot().prefs.font_size,22);assert.equal(s.snapshot().notice,'设置已在别处修改，已更新为最新');
});
test('a failure cancels an already armed queued timer until explicit retry',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);s.change({font_family:'sans'});c[1].reject(Error('offline'));await settle();assert.equal(s.snapshot().error,'offline');t.mock.timers.tick(1000);await settle();assert.equal(c.length,2);assert.equal(s.snapshot().error,'offline');
 const retry=s.retry();respond(2);await settle();assert.deepEqual(JSON.parse(c[3].options.body),{font_size:22,font_family:'sans'});respond(3,{...defaults,font_size:22,font_family:'sans'},'"2"');await retry;
});
test('a pagehide continuation from a previous generation cannot force a new edit early after persisted pageshow',async t=>{
 const storage=memory(),{store:s,calls:c,respond}=fixture(t,{actor:'alice',storage});respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);s.change({font_family:'sans'});s.pagehide();storage.items.clear();
 const event=new Event('pageshow');Object.defineProperty(event,'persisted',{value:true});s.pageshow(event);respond(2,{...defaults,font_size:24},'"3"');await settle();s.change({font_size:25});respond(1,{...defaults,font_size:22},'"2"');await settle();assert.equal(c.length,3);t.mock.timers.tick(299);await settle();assert.equal(c.length,3);t.mock.timers.tick(1);await settle();assert.equal(c.length,4);assert.equal(c[3].options.headers['If-Match'],'"3"');respond(3,{...defaults,font_size:25},'"4"');await settle();
});
test('an explicit retry read from an old generation cannot flush a resumed draft early',async t=>{
 const storage=memory(),{store:s,calls:c,respond}=fixture(t,{actor:'alice',storage});respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);c[1].reject(Error('offline'));await settle();const retry=s.retry();assert.equal(c.length,3);storage.items.clear();
 const event=new Event('pageshow');Object.defineProperty(event,'persisted',{value:true});s.pageshow(event);respond(3,{...defaults,font_size:24},'"3"');await settle();s.change({font_size:25});respond(2,defaults);await settle();assert.equal(c.length,4);await retry;t.mock.timers.tick(299);await settle();assert.equal(c.length,4);t.mock.timers.tick(1);await settle();assert.equal(c.length,5);assert.deepEqual(JSON.parse(c[4].options.body),{font_size:25});assert.equal(c[4].options.headers['If-Match'],'"3"');respond(4,{...defaults,font_size:25},'"4"');await settle();
});
test('ordinary player rate selection queues its default without retrying failed unrelated Settings intent',async t=>{
 const {store:s,calls:c,respond}=fixture(t);respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);c[1].reject(Error('offline'));await settle();const rate=s.savePlaybackRate(1.35);await settle();assert.equal(c.length,2);assert.equal(await rate,false);assert.equal(s.snapshot().error,'offline');assert.equal(s.snapshot().prefs.font_size,22);assert.equal(s.snapshot().prefs.playback_rate,1.35);t.mock.timers.tick(1000);await settle();assert.equal(c.length,2);
 const retry=s.retry();respond(2);await settle();assert.deepEqual(JSON.parse(c[3].options.body),{font_size:22,playback_rate:1.35});assert.equal(s.snapshot().prefs.playback_rate,1.35);assert.equal(s.snapshot().persistedPlaybackRate,1);respond(3,{...defaults,font_size:22,playback_rate:1.35},'"2"');await retry;assert.equal(s.snapshot().error,'');assert.equal(s.snapshot().persistedPlaybackRate,1.35);
});
test('a player explicit Retry also ignores a previous generation read after the resumed user edits',async t=>{
 const storage=memory(),{store:s,calls:c,respond}=fixture(t,{actor:'alice',storage});respond(0);await settle();s.change({font_size:22});t.mock.timers.tick(300);c[1].reject(Error('offline'));await settle();assert.equal(await s.savePlaybackRate(1.35),false);const retry=s.retry();storage.items.clear();const event=new Event('pageshow');Object.defineProperty(event,'persisted',{value:true});s.pageshow(event);respond(3,{...defaults,font_size:24,playback_rate:2},'"3"');await settle();s.change({font_size:25});respond(2,defaults);await settle();assert.equal(c.length,4);await retry;t.mock.timers.tick(300);await settle();assert.deepEqual(JSON.parse(c[4].options.body),{font_size:25});respond(4,{...defaults,font_size:25,playback_rate:2},'"4"');await settle();
});

for(const [version,attempted,shouldReplay] of [[4,null,true],[5,{font_size:22},true],[6,{font_size:22},false],[5,null,false]]){
 test(`six-field journal at 4 with attempted=${!!attempted} and remote version ${version} respects legacy Orbit accounts`,async t=>{
  const storage=memory();
  const {style,reader_text,reader_background,...base}=defaults;
  storage.setItem('taleshelf:preference-intent:alice',JSON.stringify({
   base,etag:'"4"',attempted,intent:{font_size:23},
  }));
  const {store,calls,respond}=fixture(t,{actor:'alice',storage});
  const remote={...defaults,...attempted,style:'orbit-glass',reader_text:'brown',reader_background:'green'};
  respond(0,remote,`"${version}"`);await settle();t.mock.timers.tick(0);await settle();
  assert.deepEqual(store.snapshot().prefs,shouldReplay?{...remote,font_size:23}:remote);
  assert.equal(calls.length,shouldReplay?2:1);
  if(shouldReplay){
   assert.equal(calls[1].options.headers['If-Match'],`"${version}"`);
   assert.deepEqual(JSON.parse(calls[1].options.body),{font_size:23});
  }else assert.match(store.snapshot().notice,/别处修改/);
 });
}

test('a late style response cannot roll back newer paper, mode and style edits',async t=>{
 const {store,calls,respond}=fixture(t);
 respond(0);await settle();
 store.change({style:'orbit-glass'});t.mock.timers.tick(300);
 store.change({reader_text:'brown',reader_background:'ivory',theme:'dark'});
 store.change({style:'reading-room'});
 respond(1,{...defaults,style:'orbit-glass'},'"2"');await settle();
 const latest={style:'reading-room',reader_text:'brown',reader_background:'ivory',theme:'dark'};
 assert.deepEqual(store.snapshot().prefs,{...defaults,...latest});
 t.mock.timers.tick(300);assert.equal(calls[2].options.headers['If-Match'],'"2"');
 assert.deepEqual(JSON.parse(calls[2].options.body),latest);
 calls[2].reject({status:412});await settle();
 const remote={...defaults,reader_text:'ink',style:'orbit-glass'};
 respond(3,remote,'"3"');await settle();
 assert.deepEqual(store.snapshot().prefs,remote);assert.match(store.snapshot().notice,/别处修改/);
});

test('persisted pageshow read failure drops writable version and ignores edits until retry reads a fresh ETag',async t=>{
 const storage=memory(),{store:s,calls:c,respond}=fixture(t,{actor:'alice',storage});
 assert.equal(s.snapshot().writable,false);
 respond(0,{...defaults,reader_background:'blue'},'"1"');await settle();
 assert.equal(s.snapshot().writable,true);
 const restored=new Event('pageshow');Object.defineProperty(restored,'persisted',{value:true});
 s.pageshow(restored);
 assert.equal(s.snapshot().loading,true);assert.equal(s.snapshot().writable,false);assert.equal(s.snapshot().ready,true);
 c[1].reject(Error('offline'));await settle();
 assert.equal(s.snapshot().loading,false);assert.equal(s.snapshot().ready,true);assert.equal(s.snapshot().writable,false);assert.equal(s.snapshot().error,'offline');
 s.change({reader_background:'yellow'});t.mock.timers.tick(500);await settle();
 assert.equal(s.snapshot().prefs.reader_background,'blue');assert.equal(storage.items.size,0);assert.equal(c.length,2);
 const retry=s.retry();assert.equal(c.length,3);assert.equal(c[2].options.method,undefined);
 respond(2,{...defaults,reader_background:'blue'},'"5"');await retry;
 assert.equal(s.snapshot().writable,true);assert.equal(s.snapshot().error,'');
 s.change({reader_background:'yellow'});t.mock.timers.tick(300);
 assert.equal(c.length,4);assert.equal(c[3].options.headers['If-Match'],'"5"');assert.deepEqual(JSON.parse(c[3].options.body),{reader_background:'yellow'});
 respond(3,{...defaults,reader_background:'yellow'},'"6"');await settle();
});

test('ordinary 412 read failure drops writable version until retry while versioned PATCH failure stays writable',async t=>{
 const storage=memory(),{store:s,calls:c,respond}=fixture(t,{actor:'alice',storage});
 respond(0,{...defaults,reader_background:'blue'},'"1"');await settle();
 s.change({reader_background:'ivory'});t.mock.timers.tick(300);
 c[1].reject(Error('offline'));await settle();
 assert.equal(s.snapshot().writable,true);assert.equal(s.snapshot().error,'offline');
 s.change({reader_background:'yellow'});
 assert.equal(s.snapshot().prefs.reader_background,'yellow');assert.equal(storage.items.size,1);
 const recovered=s.retry();respond(2,{...defaults,reader_background:'blue'},'"1"');await settle();
 assert.equal(c[3].options.headers['If-Match'],'"1"');assert.deepEqual(JSON.parse(c[3].options.body),{reader_background:'yellow'});
 respond(3,{...defaults,reader_background:'yellow'},'"2"');await recovered;
 s.change({reader_background:'green'});t.mock.timers.tick(300);
 c[4].reject({status:412});await settle();
 assert.equal(s.snapshot().loading,true);assert.equal(s.snapshot().writable,false);
 c[5].reject(Error('read failed'));await settle();
 assert.equal(s.snapshot().loading,false);assert.equal(s.snapshot().ready,true);assert.equal(s.snapshot().writable,false);assert.equal(s.snapshot().error,'read failed');
 s.change({reader_background:'white'});t.mock.timers.tick(500);await settle();
 assert.equal(s.snapshot().prefs.reader_background,'green');assert.equal(c.length,6);
 const fresh=s.retry();assert.equal(c.length,7);assert.equal(c[6].options.method,undefined);
 respond(6,{...defaults,reader_background:'ivory'},'"9"');await fresh;
 assert.equal(s.snapshot().writable,true);assert.equal(s.snapshot().error,'');assert.equal(s.snapshot().prefs.reader_background,'ivory');
 s.change({reader_background:'white'});t.mock.timers.tick(300);
 assert.equal(c.length,8);assert.equal(c[7].options.headers['If-Match'],'"9"');assert.deepEqual(JSON.parse(c[7].options.body),{reader_background:'white'});
 respond(7,{...defaults,reader_background:'white'},'"10"');await settle();
});

test('recovery replay 412 read failure drops writable version until retry resolves conflict and writes on the new ETag',async t=>{
 const storage=memory(),base={...defaults,reader_background:'ivory',reader_text:'brown'};
 const {store:s,calls:c,respond}=fixture(t,{actor:'alice',storage});
 respond(0,base,'"70"');await settle();
 s.change({reader_background:'blue'});t.mock.timers.tick(300);
 assert.equal(c[1].options.headers['If-Match'],'"70"');
 c[1].reject(Error('offline'));await settle();
 assert.equal(s.snapshot().writable,true);assert.equal(s.snapshot().error,'offline');
 const firstRetry=s.retry();assert.equal(c[2].options.method,undefined);
 respond(2,base,'"70"');await settle();
 assert.equal(c[3].options.method,'PATCH');assert.equal(c[3].options.headers['If-Match'],'"70"');
 assert.deepEqual(JSON.parse(c[3].options.body),{reader_background:'blue'});
 c[3].reject({status:412});await settle();
 assert.equal(c.length,5);assert.equal(c[4].options.method,undefined);
 assert.equal(s.snapshot().loading,true);assert.equal(s.snapshot().writable,false);
 c[4].reject(Error('read failed'));await firstRetry;
 assert.equal(s.snapshot().loading,false);assert.equal(s.snapshot().ready,true);assert.equal(s.snapshot().writable,false);assert.equal(s.snapshot().busy,false);assert.equal(s.snapshot().error,'read failed');
 s.change({reader_text:'ink'});assert.equal(await s.savePlaybackRate(1.5),false);t.mock.timers.tick(500);await settle();
 assert.equal(s.snapshot().prefs.reader_text,'brown');assert.equal(s.snapshot().prefs.playback_rate,1);assert.equal(c.length,5);
 const secondRetry=s.retry();assert.equal(c.length,6);assert.equal(c[5].options.method,undefined);
 const remote={...defaults,reader_background:'green',reader_text:'brown'};
 respond(5,remote,'"71"');await secondRetry;
 assert.equal(s.snapshot().writable,true);assert.equal(s.snapshot().error,'');assert.deepEqual(s.snapshot().prefs,remote);
 assert.equal(s.snapshot().notice,'设置已在别处修改，已更新为最新');assert.equal(storage.items.size,0);assert.equal(c.length,6);
 s.change({reader_text:'ink'});t.mock.timers.tick(300);
 assert.equal(c.length,7);assert.equal(c[6].options.headers['If-Match'],'"71"');assert.deepEqual(JSON.parse(c[6].options.body),{reader_text:'ink'});
 respond(6,{...remote,reader_text:'ink'},'"72"');await settle();
 assert.equal(s.snapshot().prefs.reader_text,'ink');assert.equal(s.snapshot().notice,'✓ 已保存');
});

test('recovery replay 412 read failure preserves original attempted draft in session storage for a late original commit after reload',async t=>{
 const storage=memory(),base={...defaults,reader_background:'ivory',reader_text:'brown'};
 const {store:s,calls:c,respond}=fixture(t,{actor:'alice',storage});
 respond(0,base,'"70"');await settle();
 s.change({reader_background:'blue'});t.mock.timers.tick(300);
 c[1].reject(Error('response lost'));await settle();
 s.change({reader_text:'ink'});
 const firstRetry=s.retry();respond(2,base,'"70"');await settle();
 assert.equal(c[3].options.headers['If-Match'],'"70"');
 assert.deepEqual(JSON.parse(c[3].options.body),{reader_background:'blue',reader_text:'ink'});
 // The original blue-only request commits late as v71, rejecting the combined replay with 412, then GET fails.
 c[3].reject({status:412});await settle();
 assert.equal(s.snapshot().loading,true);assert.equal(s.snapshot().writable,false);
 c[4].reject(Error('read failed'));await firstRetry;
 assert.equal(s.snapshot().loading,false);assert.equal(s.snapshot().writable,false);assert.equal(s.snapshot().error,'read failed');
 const savedDraft=JSON.parse(storage.getItem('taleshelf:preference-intent:alice'));
 assert.equal(savedDraft.etag,'"70"');
 assert.deepEqual(savedDraft.attempted,{reader_background:'blue'});
 assert.deepEqual(savedDraft.intent,{reader_background:'blue',reader_text:'ink'});
 s.change({font_size:26});assert.equal(await s.savePlaybackRate(1.5),false);
 assert.deepEqual(JSON.parse(storage.getItem('taleshelf:preference-intent:alice')),savedDraft);
 s.pagehide();s.stop();
 const nextCalls=[],reloaded=new PreferencesStore({requestWithMeta:(path,options={})=>new Promise((resolve,reject)=>nextCalls.push({path,options,resolve,reject}))},{actor:'alice',storage});
 t.after(()=>reloaded.stop());reloaded.start();
 nextCalls[0].resolve({body:{...base,reader_background:'blue'},etag:'"71"'});await settle();
 assert.equal(reloaded.snapshot().notice,'');
 assert.equal(reloaded.snapshot().prefs.reader_background,'blue');assert.equal(reloaded.snapshot().prefs.reader_text,'ink');
 t.mock.timers.tick(0);await settle();
 assert.equal(nextCalls.length,2);assert.equal(nextCalls[1].options.headers['If-Match'],'"71"');
 assert.deepEqual(JSON.parse(nextCalls[1].options.body),{reader_text:'ink'});
 nextCalls[1].resolve({body:{...base,reader_background:'blue',reader_text:'ink'},etag:'"72"'});await settle();
 assert.equal(reloaded.snapshot().writable,true);assert.equal(reloaded.snapshot().prefs.reader_text,'ink');assert.equal(storage.items.size,0);
});
