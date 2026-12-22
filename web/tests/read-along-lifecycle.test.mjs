import { test } from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { create, act } from "react-test-renderer";
import { useReadAlong } from "../src/features/reading/useReadAlong.ts";
import { revisionIndex } from '../src/features/reading/word-timings.ts';
import {ApiError} from '../src/api/client.ts';
const index = revisionIndex('正文');
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
const dto = (id) => ({ body: {version:1,granularity:'word',chunks:[{range:[0,2],start:0,end:1}],words:[{range:[0,1],start:0,end:.5},{range:[1,2],start:.5,end:1}]}, headers: new Headers({'x-rendition-id':id,'x-section-id':'s','x-revision-id':'r','x-current-revision-id':'r','x-alignment-status':'done'}) });
test("rapid rendition/route/revision changes and disabling never publish an older timing read", async () => {
  const pending = [];
  const api = {
    requestWithMeta: (_path, options) =>
      new Promise((resolve) => pending.push({ options, resolve })),
  };
  let latest;
  const observed = [];
  function Harness(props) {
    latest = useReadAlong(api, props.on, props.id, props.generation, index);
    observed.push(latest.value?.rendition_id ?? null);
    return null;
  }
  let tree;
  await act(async () => {
    tree = create(
      React.createElement(Harness, {
        on: true,
        id: "a",
        generation: "route-1",
      }),
    );
  });
  await act(async () =>
    tree.update(
      React.createElement(Harness, {
        on: true,
        id: "b",
        generation: "route-2",
      }),
    ),
  );
  assert.equal(pending[0].options.signal.aborted, true);
  await act(async () => pending[1].resolve(dto("b")));
  assert.equal(latest.value.rendition_id, "b");
  await act(async () => pending[0].resolve(dto("a")));
  assert.equal(latest.value.rendition_id, "b");
  await act(async () =>
    tree.update(
      React.createElement(Harness, {
        on: true,
        id: "b",
        generation: "revision-3",
      }),
    ),
  );
  assert.equal(
    latest.value,
    null,
    "same rendition must revalidate after a current revision transition",
  );
  await act(async () =>
    tree.update(
      React.createElement(Harness, {
        on: false,
        id: "b",
        generation: "revision-3",
      }),
    ),
  );
  await act(async () => pending[2].resolve(dto("b")));
  assert.equal(latest.value, null);
  assert.equal(observed.includes("a"), false);
  await act(async () => tree.unmount());
});

test('unchanged serialized timing polls preserve value identity and render count; changed last-good attempts update without reload', async t => {
  t.mock.timers.enable({apis:['setTimeout']});
  let response=dto('a'), calls=0, renders=0, latest;
  const api={requestWithMeta:async()=>{calls++;return response;}};
  function Harness(){renders++;latest=useReadAlong(api,true,'a','r',index);return null;}
  let tree;await act(async()=>{tree=create(React.createElement(Harness));});
  const value=latest.value,before=renders;
  await act(async()=>t.mock.timers.tick(30000));
  await act(async()=>t.mock.timers.tick(30000));
  assert.equal(calls,3);assert.equal(latest.value,value);assert.equal(renders,before);
  response={...dto('a'),headers:new Headers({...Object.fromEntries(dto('a').headers),'x-alignment-status':'running'})};
  await act(async()=>t.mock.timers.tick(30000));
  assert.equal(latest.status,'running');assert.equal(latest.value.quality,'word');
  response={...dto('a'),headers:new Headers({...Object.fromEntries(dto('a').headers),'x-alignment-status':'failed'})};
  await act(async()=>t.mock.timers.tick(30000));
  assert.equal(latest.status,'failed');assert.equal(latest.value.quality,'word');
  response=dto('a');response.body.words[1].start=.7;
  await act(async()=>t.mock.timers.tick(30000));
  assert.equal(latest.value.chunks[1].start_ms,700);
  await act(async()=>tree.unmount());
});

test('a missing or malformed v1 uses only explicit authorized legacy chunks and authoritative status', async()=>{
  const calls=[];
  const legacy={rendition_id:'a',section_id:'s',revision_id:'r',current_revision_id:'r',cue_version:'stored-chunks-v1',offset_unit:'unicode_codepoint',time_unit:'millisecond',quality:'chunk',duration_ms:100,chunks:[{start_char:0,end_char:2,start_ms:0,end_ms:100}]};
  const api={requestWithMeta:async()=>{throw new ApiError('http','missing',404);},request:async(path,options)=>{calls.push({path,options});return path.endsWith('/timings')?legacy:{status:'failed',granularity:'chunk'};}};
  let latest,tree;function Harness(){latest=useReadAlong(api,true,'a','r',index);return null;}
  await act(async()=>{tree=create(React.createElement(Harness));});
  assert.equal(latest.value.quality,'chunk');assert.equal(latest.status,'failed');
  assert.deepEqual(calls[0].options.query,{format:'stored-chunks-v1'});assert.equal(calls.length,2);
  await act(async()=>tree.unmount());
});

test('an in-flight timing read is serialized and an exact client replacement retires its late response',async t=>{
  t.mock.timers.enable({apis:['setTimeout']});
  const pending=[];const old={requestWithMeta:(_path,options)=>new Promise(resolve=>pending.push({resolve,options}))};
  const fresh={requestWithMeta:async()=>dto('a')};let latest,tree;
  function Harness({api}){latest=useReadAlong(api,true,'a','r',index);return null;}
  await act(async()=>{tree=create(React.createElement(Harness,{api:old}));});
  await act(async()=>t.mock.timers.tick(30000));assert.equal(pending.length,1);
  await act(async()=>tree.update(React.createElement(Harness,{api:fresh})));const current=latest.value;
  assert.equal(pending[0].options.signal.aborted,true);
  await act(async()=>pending[0].resolve(dto('other')));assert.equal(latest.value,current);
  await act(async()=>tree.unmount());
});
test("TTS-14b reader status carries the audio completeness verdict from the sidecar header", async t => {
  t.mock.timers.enable({apis:['setTimeout']});
  let response=dto('a'), latest;
  const api={requestWithMeta:async()=>response};
  function Harness(){latest=useReadAlong(api,true,'a','r',index);return null;}
  let tree;await act(async()=>{tree=create(React.createElement(Harness));});
  assert.equal(latest.audioIncomplete,undefined);
  response={...dto('a'),headers:new Headers({...Object.fromEntries(dto('a').headers),'x-audio-incomplete':'warning'})};
  await act(async()=>t.mock.timers.tick(30000));
  assert.equal(latest.status,'done');assert.equal(latest.audioIncomplete,'warning');
  await act(async()=>tree.unmount());
});
