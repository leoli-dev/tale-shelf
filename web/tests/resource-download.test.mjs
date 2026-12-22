import {test} from 'node:test';
import assert from 'node:assert/strict';
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {register} from 'node:module';

register('./tsx-hooks.mjs',import.meta.url);
const {AudioDownload}=await import('../src/ui/AudioDownload.tsx');
const {ReviewAudio}=await import('../src/features/tts/ReviewAudio.tsx');
const {matchRoute}=await import('../src/routes.ts');

test('resource management requires the admin route guard',()=>{
 assert.equal(matchRoute('/admin/resources').admin,true);
});

test('download names keep the correct extension and distinguish versions',()=>{
 const id='01234567-1234-1234-1234-123456789abc';
 const render=props=>renderToStaticMarkup(React.createElement(AudioDownload,{id,label:'第一章/入夜',...props}));
 assert.match(render({}),new RegExp('href="/api/v1/audio/'+id+'/file"'));
 assert.match(render({}),/download="第一章_入夜-01234567.mp3"/);
 for(const extension of ['wav','txt']){
  const html=render({extension,src:'/api/v1/admin/resources/voice/'+id});
  assert.ok(html.includes('download="第一章_入夜-01234567.'+extension+'"'));
 }
});

test('review downloads use the same digest-bound file as playback',()=>{
 const html=renderToStaticMarkup(React.createElement(ReviewAudio,{id:'job',digest:'a/b',label:'待复核'}));
 for(const attribute of ['src','href'])assert.ok(html.includes(attribute+'="/api/v1/jobs/job/quality/a%2Fb/preview"'));
 assert.match(html,/download="待复核-job.mp3"/);
});
