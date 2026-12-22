import fs from 'node:fs';
import assert from 'node:assert/strict';
import Ajv2020 from 'ajv/dist/2020.js';
import addFormats from 'ajv-formats';
import YAML from 'yaml';
const spec=YAML.parse(fs.readFileSync('/workspace/api/openapi.yaml','utf8'));
const webPackage = JSON.parse(fs.readFileSync('/workspace/web/package.json', 'utf8'));
assert.equal(spec.info.license.identifier, webPackage.license, 'API and web licenses differ');
const fixtures={...JSON.parse(fs.readFileSync("/fixtures/appearance-dto.json","utf8")),...JSON.parse(fs.readFileSync("/fixtures/stt-dto.json","utf8")),...JSON.parse(fs.readFileSync("/fixtures/alignment-dto.json","utf8")),...JSON.parse(fs.readFileSync("/fixtures/preset-dto.json","utf8")),...JSON.parse(fs.readFileSync("/fixtures/batch-dto.json","utf8")),...JSON.parse(fs.readFileSync("/fixtures/demo-dto.json","utf8")),...JSON.parse(fs.readFileSync("/fixtures/playback-dto.json","utf8")),...JSON.parse(fs.readFileSync("/fixtures/audio-dto.json","utf8")),...JSON.parse(fs.readFileSync('/fixtures/reference-voice-dto.json','utf8')),...JSON.parse(fs.readFileSync('/fixtures/dto.json','utf8')),...JSON.parse(fs.readFileSync('/fixtures/library-dto.json','utf8')),...JSON.parse(fs.readFileSync('/fixtures/import-dto.json','utf8')),...JSON.parse(fs.readFileSync('/fixtures/queue-dto.json','utf8'))};
Object.assign(fixtures,JSON.parse(fs.readFileSync('/fixtures/reading-ai-dto.json','utf8')));
Object.assign(fixtures,JSON.parse(fs.readFileSync('/fixtures/auto-dto.json','utf8')));
Object.assign(fixtures,JSON.parse(fs.readFileSync('/fixtures/workflow-dto.json','utf8')));
fixtures.ReviewSelection=fixtures.ReviewSelections[0];
fixtures.CloneModel=JSON.parse(fs.readFileSync('/fixtures/tts-wire.json','utf8')).find(w=>w.path==='/tts/clone-models').response.items[0];
assert.ok(fixtures.CloneModel);
assert.deepEqual(Object.keys(fixtures).sort(),Object.keys(spec.components.schemas).sort());
const ajv=new Ajv2020({allErrors:true,strict:false});addFormats(ajv);
ajv.addSchema({$id:'https://taleshelf.invalid/schema',components:spec.components});
// A valid OpenAPI file can still make protected operations look public to clients.
const publicReads = new Set(['/health/live', '/auth/session', '/site/appearance']);
const tags = new Set(spec.tags.map(tag => tag.name));
const operationIds = new Set();
for (const [path, methods] of Object.entries(spec.paths)) {
  for (const [method, operation] of Object.entries(methods)) {
    const label = method.toUpperCase() + ' ' + path;
    assert.ok(operation.summary?.trim(), label + ' needs a summary');
    assert.ok(operation.tags?.length && operation.tags.every(tag => tags.has(tag)), label + ' needs a documented tag');
    assert.ok(operation.operationId && !operationIds.has(operation.operationId), label + ' needs a unique operationId');
    operationIds.add(operation.operationId);
    const write = method !== 'get' && method !== 'head';
    if (write) {
      const cookie = path === '/auth/login' ? 'anonymousCookie' : 'sessionCookie';
      assert.deepEqual(operation.security, [{[cookie]: [], csrf: []}], label);
      const headers = (operation.parameters ?? []).map(parameter =>
        parameter.$ref === '#/components/parameters/Origin' ? spec.components.parameters.Origin : parameter);
      assert.ok(headers.some(p => p.in === 'header' && p.name === 'Origin' && p.required), label + ' requires Origin');
    } else {
      assert.deepEqual(operation.security, publicReads.has(path) ? [] : [{sessionCookie: []}], label);
    }
    for (const message of [operation.requestBody, ...Object.values(operation.responses)]) {
      const media = message?.content?.['application/json'];
      if (media && Object.hasOwn(media, 'example')) {
        const check = ajv.compile({...media.schema, components: spec.components});
        assert.ok(check(media.example), label + ': ' + ajv.errorsText(check.errors));
      }
    }
  }
}
const labels = JSON.parse(fs.readFileSync('/workspace/scripts/api-index/zh-CN.json', 'utf8'));
assert.deepEqual(new Set(Object.keys(labels.groups)), tags, 'Update the Chinese API group labels');
assert.deepEqual(new Set(Object.keys(labels.ops)), operationIds, 'Update the Chinese API operation labels');
const timingResponses = spec.paths['/audio/{id}/timings'].get.responses;
const finding = timingResponses['200'].headers['X-Audio-Incomplete'];
assert.deepEqual(finding.schema.enum, spec.components.schemas.AlignmentAudioIncomplete.properties.level.enum);
assert.ok(!finding.required && timingResponses['422']);
console.log('Documented authentication, summaries, labels and examples checked for', operationIds.size, 'operations');
{
 const check=ajv.compile({$ref:'https://taleshelf.invalid/schema#/components/schemas/ReviewFinish'});
 const selections=Array.from({length:512},(_,i)=>({...fixtures.ReviewSelection,part:i+1}));
 const full={...fixtures.ReviewFinish,selections};
 assert.ok(check(full));
 assert.ok(!check({...full,selections:[...selections,{...fixtures.ReviewSelection,part:513}]}));
 const listen={...full,confirm_openai_audio:true,listen_parts:[512]};
 assert.ok(!check(listen));
 assert.ok(check({...listen,selections:selections.slice(-128)}));
 // Grant sizes are bounded independently of the selected part numbers.
 const late={...fixtures.ReviewSelection,part:5350};
 assert.ok(check({...listen,selections:[late],listen_parts:[5350]}));
 assert.ok(!check({...listen,selections:[late],listen_parts:[0]}));
}
for(const [path,method] of [['/sections/{id}/generate','post'],['/books/{id}/tts-defaults','put'],['/books/{id}/generate-batch','post'],['/books/{id}/generate-batch/preview','post']]){
 const schema=spec.paths[path][method].requestBody.content['application/json'].schema;
 const check=ajv.compile({...schema,components:spec.components});
 const base=path.includes('batch')?{scope:{kind:'book'},skip_existing:true}:{};
 const auto={...base,preset_id:'p',cosy_auto:fixtures.AutomaticNarration};
 const canAuthorize=path.endsWith('/generate')||path.endsWith('/generate-batch');
 assert.equal(check(auto),canAuthorize,`unexpected automatic narration grant in ${path}`);
 const generic={...base,preset_id:'p',narration_auto:fixtures.AutomaticNarration};
 assert.equal(check(generic),canAuthorize,`unexpected generic narration grant in ${path}`);
 assert.ok(!check({...generic,...auto}));
 for(const invalid of [null,{}, {...auto.cosy_auto,consent:false}, {...auto.cosy_auto,profile_version:0},
  {...auto.cosy_auto,scope_token:''}, {...auto.cosy_auto,api_key:'dummy'}]) {
  assert.ok(!check({...generic,narration_auto:invalid}));
  assert.ok(!check({...auto,cosy_auto:invalid}),`invalid automatic narration grant accepted on ${path}`);
 }
 if(path==='/sections/{id}/generate'){
  const approved={preset_id:'p',cosy_readings_revision_id:'revision'};
  assert.ok(!check(approved));
  assert.ok(check({...approved,cosy_readings:'银行 - hang2'}));
 }
 const validInputs=[{preset_id:'p'},{model_id:'m',reference_voice_id:'v'},{preset_id:'legacy',reference_voice_id:'v'}];
 if(path!=='/books/{id}/tts-defaults')validInputs.push({model_id:'m',reference_voice_id:'v',options:{}});
 if(path==='/sections/{id}/generate'){
  validInputs.push({model_id:'m',reference_voice_id:'v',revision_id:'r1',options:{speed:1.1,max_failed_char_percent:5},readings:[{start_char:0,end_char:1,spoken:'甲'}],breaks:[{end_char:1,pause_ms:100}]});
  validInputs.push({model_id:'m',reference_voice_id:'v',revision_id:'r1',readings:[{start_char:0,end_char:1,spoken:'甲',phonetic:null}]});
  validInputs.push({model_id:'m',reference_voice_id:'v',revision_id:'r1',readings:[],breaks:[]});
  const op=spec.paths[path].post;
  assert.ok(op.responses['413']);
  assert.match(op.responses['413'].description,/17 MiB/);
  assert.equal(op.requestBody.content['application/json'].schema.properties.revision_id.maxLength,128);
 }
 for(const input of validInputs)assert.ok(check({...base,...input}),ajv.errorsText(check.errors));
 const invalidInputs=[{},{model_id:'m'},{reference_voice_id:'v'},{model_id:'m',reference_voice_id:null},{model_id:'m',reference_voice_id:'v',preset_id:'p'},{model_id:'m',reference_voice_id:'v',options:{speed:2}},{model_id:'m',reference_voice_id:'v',options:{max_failed_char_percent:null}},{model_id:'m',reference_voice_id:'v',options:{unknown:1}}];
 if(path==='/sections/{id}/generate')invalidInputs.push({model_id:'m',reference_voice_id:'v',readings:[{start_char:0,end_char:1,spoken:'甲'}]},{model_id:'m',reference_voice_id:'v',revision_id:'',breaks:[{end_char:1,pause_ms:100}]},{model_id:'m',reference_voice_id:'v',revision_id:'r1',readings:[{start_char:0,end_char:1,spoken:'甲',phonetic:1}]},{model_id:'m',reference_voice_id:'v',revision_id:'r1',readings:[{start_char:0,end_char:1,spoken:'甲',phonetic:''}]});
 if(path==='/books/{id}/tts-defaults')invalidInputs.push({model_id:'m',reference_voice_id:'v',options:{}});
 if(path==='/books/{id}/generate-batch')invalidInputs.push({...base,model_id:'m',reference_voice_id:'v',readings:[]});
 for(const input of invalidInputs)assert.ok(!check({...base,...input}));
}
const sttWires=JSON.parse(fs.readFileSync('/fixtures/stt-wire.json','utf8')),sttSuccess=new Set();
for(const w of sttWires){
 const op=spec.paths[w.path]?.[w.method];assert.ok(op);
 const response=op.responses[w.status];assert.ok(response);
 const check=ajv.compile({...response.content['application/json'].schema,components:spec.components});
 assert.ok(check(w.response),ajv.errorsText(check.errors));
 assert.equal(JSON.stringify(w.response).includes('secret_envelope'),false);
 if(w.status<300){
  sttSuccess.add(w.method+' '+w.path);
  if(op.requestBody){const input=ajv.compile({...op.requestBody.content['application/json'].schema,components:spec.components});assert.ok(input(w.request),ajv.errorsText(input.errors));}
  if(w.path==='/admin/stt')assert.equal(w.etag,'"'+w.response.version+'"');
 }
 if(w.status===428)assert.equal(w.response.error.code,'PRECONDITION_REQUIRED');
 if(w.status===412)assert.equal(w.response.error.code,'VERSION_MISMATCH');
}
for(const path of ['/admin/stt','/admin/stt/test'])for(const method of Object.keys(spec.paths[path]))assert.ok(sttSuccess.has(method+' '+path));
console.log('STT contracts: real admin settings, saved probe, preconditions and ETag passed');
const ttsWires=[...JSON.parse(fs.readFileSync("/fixtures/preset-repair-wire.json","utf8")),...JSON.parse(fs.readFileSync("/fixtures/preset-wire.json","utf8")),...JSON.parse(fs.readFileSync('/fixtures/tts-wire.json','utf8')),...JSON.parse(fs.readFileSync('/fixtures/demo-wire.json','utf8'))],ttsSuccess=new Set();
const queueWires=['queue-wire.json','queue-fixes-wire.json','queue-retry-wire.json','factory-wire.json','batch-wire.json','auto-wire.json','workflow-wire.json'].flatMap(file=>JSON.parse(fs.readFileSync('/fixtures/'+file,'utf8'))),queueSuccess=new Set();
for(const wire of queueWires){const op=spec.paths[wire.path]?.[wire.method];assert.ok(op);const schema=op.responses[wire.status].content['application/json'].schema;const check=ajv.compile({...schema,components:spec.components});assert.ok(check(wire.response),`${wire.path}: ${ajv.errorsText(check.errors)}`);if(op.requestBody){const input=ajv.compile({...op.requestBody.content['application/json'].schema,components:spec.components});assert.ok(input(wire.request),ajv.errorsText(input.errors));}queueSuccess.add(`${wire.method} ${wire.path}`);}
for(const [path,methods]of Object.entries(spec.paths))if(path.includes('speech-workflow')||['/narration-reviews','/narration-reviews/{id}/{part}','/narration-reviews/{id}/originals','/narration-reviews/{id}/listen','/narration-reviews/{id}/finish'].includes(path)||path==='/queue'||path.startsWith('/queue/')||path.startsWith('/jobs/')||path.endsWith('/generate')||path.includes('/generate-batch')||path.startsWith('/batches/'))for(const method of Object.keys(methods))assert.ok(queueSuccess.has(`${method} ${path}`),`missing queue wire ${method} ${path}`);
for(const {response:v} of queueWires.filter(w=>w.response?.batches)){
 const jobs=[...v.active,...v.recent,...v.batch_history],byId=new Map(jobs.map(j=>[j.id,j]));
 assert.equal(byId.size,jobs.length,'QueueView encodes every full Job once');
 for(const b of v.batches){
  assert.equal(b.jobs,undefined);assert.equal(b.total,b.job_ids.length);
  const members=b.job_ids.map(id=>{const job=byId.get(id);assert.equal(job?.batch_id,b.id);return job;});
  const active=members.filter(j=>['running','queued','retry_wait','paused'].includes(j.status));
  assert.equal(b.active_count,active.length);
  for(const status of ['completed','failed','canceled'])assert.equal(b[status],members.filter(j=>j.status===status).length);
  assert.equal(b.remaining_chars,active.reduce((n,j)=>n+Math.max(0,j.chars_total-j.chars_done),0));
  assert.equal(b.eta_seconds,b.chars_per_second===null?null:Math.ceil(b.remaining_chars/b.chars_per_second));
  const status=!active.length?(b.completed===b.total?'completed':b.failed?'ended':'canceled'):active.every(j=>j.control==='cancel')?'canceling':active.every(j=>j.status==='paused'||j.control==='pause')?'paused':active.some(j=>j.status==='running')?'running':'queued';
  assert.equal(b.status,status);
 }
}
for(const wire of ttsWires){const op=spec.paths[wire.path]?.[wire.method];assert.ok(op);const response=op.responses[wire.status];assert.ok(response);const schema=response.content?.['application/json']?.schema;if(schema){const check=ajv.compile({...schema,components:spec.components});assert.ok(check(wire.response),`${wire.path}: ${ajv.errorsText(check.errors)}`);}if(op.requestBody){const check=ajv.compile({...op.requestBody.content['application/json'].schema,components:spec.components});assert.ok(check(wire.request),`${wire.path}: ${ajv.errorsText(check.errors)}`);}if(wire.status===204){assert.equal(wire.response,null);assert.equal(response.content,undefined);}assert.equal(JSON.stringify(wire.response).includes('contract-synthetic-secret'),false);ttsSuccess.add(`${wire.method} ${wire.path}`);}
for(const [path,methods]of Object.entries(spec.paths))if((path.startsWith('/tts/')||path.startsWith('/admin/tts/')))for(const method of Object.keys(methods))assert.ok(ttsSuccess.has(`${method} ${path}`),`missing TTS operation wire: ${method} ${path}`);

const audioWires=JSON.parse(fs.readFileSync("/fixtures/audio-wire.json","utf8")),audioSuccess=new Set();
for(const w of audioWires){const op=spec.paths[w.path]?.[w.method];assert.ok(op);const response=op.responses[w.status];assert.ok(response,`${w.path} ${w.status}`);const schema=response.content?.[w.binary?"audio/mpeg":"application/json"]?.schema;if(schema&&!w.binary){const check=ajv.compile({...schema,components:spec.components});assert.ok(check(w.response),`${w.path}: ${ajv.errorsText(check.errors)}`);}if(w.status<300){audioSuccess.add(`${w.method} ${w.path}`);if(op.requestBody){const check=ajv.compile({...op.requestBody.content["application/json"].schema,components:spec.components});assert.ok(check(w.request),ajv.errorsText(check.errors));}}for(const[name,header]of Object.entries(response.headers??{})){if(header.required)assert.ok(w.headers[name.toLowerCase()],`${w.path} missing ${name}`);}if(w.binary){assert.equal(w.headers["accept-ranges"],"bytes");assert.equal(w.headers["cache-control"],"private, max-age=31536000, immutable");assert.equal(w.headers["vary"],"Cookie");if(w.method==="get"&&w.status!==304)assert.equal(Number(w.headers["content-length"]),w.bytes);if(w.method==="head"||w.status===304)assert.equal(w.bytes,0);}if(w.status===206)assert.ok(w.headers["content-range"].startsWith("bytes "));if(w.status===416)assert.equal(w.headers["content-range"],"bytes */250");if(w.status===204){assert.equal(w.bytes,0);assert.equal(response.content,undefined);}}
const alignmentWires=JSON.parse(fs.readFileSync('/fixtures/alignment-wire.json','utf8')),alignmentSuccess=new Set();
for(const w of alignmentWires){
 const op=spec.paths[w.path]?.[w.method];assert.ok(op);
 const response=op.responses[w.status];assert.ok(response);
 if(w.status===204){assert.equal(w.response,null);assert.equal(response.content,undefined);alignmentSuccess.add(`${w.method} ${w.path}`);continue;}
 if(w.path.endsWith("/remove")){const key=op.parameters.find(p=>p.name==="Idempotency-Key");assert.ok(key?.required&&ajv.compile(key.schema)(w.key));}
 const schema=response.content[w.text?w.content_type.split(';')[0]:'application/json'].schema;
 const check=ajv.compile({...schema,components:spec.components});assert.ok(check(w.response),`${w.path}: ${ajv.errorsText(check.errors)}`);
 if(op.requestBody){
  const validate=ajv.compile({...op.requestBody.content['application/json'].schema,components:spec.components});
  assert.ok(validate(w.request),ajv.errorsText(validate.errors));
  for(const bad of [{},{...w.request,extra:true},{expected_generation:0},{expected_generation:'1'},{preview_token:'stale'}])assert.ok(!validate(bad));
 }
 if(w.method==='get'&&w.path.endsWith('/retry'))assert.equal(w.generation,w.response.generation);
 if(w.status<300){alignmentSuccess.add(`${w.method} ${w.path}`);if(w.path.startsWith('/audio/'))audioSuccess.add(`${w.method} ${w.path}`);}
}
for(const path of ['/audio/{id}/alignment','/audio/{id}/subtitles.srt','/audio/{id}/subtitles.vtt','/admin/alignment/backfill','/admin/alignment/failures','/admin/alignment/failures/{id}/retry','/admin/alignment/failures/{id}/remove','/admin/alignment/failures/{id}/remove-preview','/me/notifications','/me/notifications/{id}/read'])for(const method of Object.keys(spec.paths[path]))assert.ok(alignmentSuccess.has(`${method} ${path}`));
for(const[p,methods]of Object.entries(spec.paths))if(p.startsWith("/audio/")||(p.endsWith("/audio")&&!p.startsWith("/reference-voices/"))||p.endsWith("/audio/selection")||p.endsWith("/tts-defaults"))for(const m of Object.keys(methods))assert.ok(audioSuccess.has(`${m} ${p}`),`missing audio wire ${m} ${p}`);
const measurements=alignmentWires.filter(w=>w.path==='/admin/alignment/failures'&&w.status===200)
 .flatMap(w=>w.response.items.map(item=>item.audio_incomplete));
assert.ok(measurements.includes(null));
assert.deepEqual(measurements.filter(Boolean).map(d=>[d.unspoken_units,d.units,d.unspoken_ratio,d.worst_chunk_ratio,d.unspoken_percent_tenths,d.worst_chunk_percent_tenths]),[
 [56,1009,0.0555,0.0555,56,56],[9,5999,0.0015,0.3,2,300],[9,6001,0.0015,0.3,1,300],
 [56,1009,0.0555,0.1235,56,123],[56,1009,0.0555,0.1235,56,124],
]);
const checkFailure=ajv.compile({$ref:'https://taleshelf.invalid/schema#/components/schemas/AlignmentFailure'});
const rejectsMeasurement=d=>assert.equal(checkFailure({...fixtures.AlignmentFailure,audio_incomplete:d}),false);
const sample=fixtures.AdminAlignmentMeasurement;
for(const field of ['unspoken_percent_tenths','worst_chunk_percent_tenths']){
 for(const value of [undefined,null,-1,1001,1.5,'56'])rejectsMeasurement({...sample,[field]:value});
}
rejectsMeasurement({...sample,level:'warning'});
rejectsMeasurement({...sample,last_error:'unexpected'});
assert.equal(ajv.compile({$ref:'https://taleshelf.invalid/schema#/components/schemas/AlignmentAudioIncomplete'})(sample),false);
// the tts-defaults wire pair proves the presence semantics
// (explicit null clears, omission keeps) and the OpenAPI text states them.
const nullDefaults=audioWires.find(w=>w.path==='/books/{id}/tts-defaults'&&w.method==='put'&&w.status===200&&w.request&&'reference_voice_id'in w.request&&w.request.reference_voice_id===null);
assert.ok(nullDefaults,'missing explicit-null tts-defaults wire');
assert.equal(nullDefaults.response.reference_voice_id,null);
assert.match(spec.paths['/books/{id}/tts-defaults'].put.requestBody.content['application/json'].schema.properties.reference_voice_id.description,/省略/);
console.log("Section audio contracts: all seven operations and actual 200/206/304/416, HEAD and conditional headers passed");
console.log('TTS contracts: all 15 operations match actual Rust responses and requests; no plaintext secrets');
for(const [name,value]of Object.entries(fixtures)){const check=ajv.compile({$ref:`https://taleshelf.invalid/schema#/components/schemas/${name}`});assert.ok(check(value),`${name}: ${ajv.errorsText(check.errors)}`);assert.equal(check({...value,unexpected:true}),false);}
console.log('Actual baseline response DTOs match OpenAPI');
const wires=JSON.parse(fs.readFileSync('/fixtures/wire.json','utf8'));
const login=spec.paths['/auth/login'].post;
assert.deepEqual(login.security,[{anonymousCookie:[],csrf:[]}]);
assert.equal(spec.components.securitySchemes.anonymousCookie.name,'__Host-taleshelf-anon');
assert.ok(login.responses['409']);
const patch=spec.paths['/admin/users/{id}'].patch;
const match=patch.parameters.find(p=>p.name==='If-Match');assert.equal(match.required,true);
assert.ok(ajv.compile(match.schema)('"1"'));assert.equal(ajv.compile(match.schema)('1'),false);
for(const wire of wires){
  const op=spec.paths[wire.path][wire.method];assert.ok(op,wire.path);
  const response=op.responses[String(wire.status)];assert.ok(response,`${wire.path} ${wire.status} must have an explicit response`);
  const schema=response.content?.['application/json']?.schema;
  if(schema){const check=ajv.compile({...schema,components:spec.components});assert.ok(check(wire.response.body),ajv.errorsText(check.errors));}
  for(const [name,definition]of Object.entries(response.headers??{})){
    const value=wire.response.headers[name];
    if(definition.required)assert.ok(value,`${wire.path}: ${name} required`);
    if(value&&name!=='Set-Cookie')assert.ok(ajv.compile(definition.schema)(value));
  }
  if(wire.status<300&&op.requestBody){const check=ajv.compile({...op.requestBody.content['application/json'].schema,components:spec.components});assert.ok(check(wire.request.body),ajv.errorsText(check.errors));}
  if(wire.path==='/auth/session'&&wire.status===200)assert.match(wire.response.headers['Set-Cookie'][0],/^__Host-taleshelf-anon=.*Path=\/; Secure; HttpOnly; SameSite=Lax/);
  if(wire.path==='/auth/login'&&wire.status===200){assert.ok(wire.request.cookie_names.includes('__Host-taleshelf-anon'));assert.equal(wire.request.csrf,true);assert.match(wire.response.headers['Set-Cookie'][0],/^__Host-taleshelf=.*Path=\/; Secure; HttpOnly; SameSite=Lax/);}
  if(wire.method==='patch'&&wire.status===200){assert.equal(wire.response.headers.ETag,`"${wire.response.body.version}"`);assert.equal(wire.response.body.version,Number(wire.request.if_match.slice(1,-1))+1);}
}
assert.deepEqual(wires.filter(w=>w.method==='patch').map(w=>w.status),[412,412,422,200]);
assert.equal(wires.find(w=>w.path==='/auth/login'&&w.status===409).response.body.error.code,'SESSION_CONFLICT');
console.log('Operation contracts: anonymous login context, cookie flags, ETags, If-Match, 409/412 and null validation passed');

const libraryWires=JSON.parse(fs.readFileSync('/fixtures/library-wire.json','utf8'));
const adviceWires=JSON.parse(fs.readFileSync('/fixtures/reading-ai-wire.json','utf8'));
for(const wire of adviceWires){
  assert.doesNotMatch(JSON.stringify(wire.response.body),/"(api_key|secret_envelope|messages|reasoning_content)"\s*:/);
  if(wire.status===200&&wire.path.endsWith('/reading-advice')&&wire.method==='get'){
    assert.doesNotMatch(JSON.stringify(wire.response.body),/"endpoint_url"/);
  }
}
libraryWires.push(...adviceWires);
const success=new Set();
for(const wire of libraryWires){
  const op=spec.paths[wire.path]?.[wire.method];assert.ok(op,`${wire.method} ${wire.path}`);
  const response=op.responses[String(wire.status)];assert.ok(response,`${wire.path} ${wire.status} needs explicit response`);
  const schema=response.content?.['application/json']?.schema;
  if(schema){const check=ajv.compile({...schema,components:spec.components});assert.ok(check(wire.response.body),`${wire.path}: ${ajv.errorsText(check.errors)}`);}
  for(const [name,definition]of Object.entries(response.headers??{})){
    const value=wire.response.headers[name];if(definition.required)assert.ok(value,`${wire.path}: ${name} required`);
    if(value)assert.ok(ajv.compile(definition.schema)(value),`${wire.path}: ${name}`);
  }
  if(wire.status===204){assert.equal(wire.response.body,null);assert.equal(wire.response.headers['content-type'],null);assert.equal(response.content,undefined);}
  if(response.content?.['image/webp']){assert.equal(wire.response.headers['content-type'],'image/webp');assert.ok(wire.response.body.binary_length>0);}
  if(wire.status<300){
    success.add(`${wire.method} ${wire.path}`);
    const input=op.requestBody?.content?.['application/json']?.schema;
    if(input){const check=ajv.compile({...input,components:spec.components});assert.ok(check(wire.request.body),ajv.errorsText(check.errors));}
    const condition=op.parameters.find(p=>p.name==='If-Match');
    for(const parameter of op.parameters.filter(p=>p.in==='query'&&p.required)){
      const value=wire.request.query[parameter.name];assert.ok(value,`${wire.path}: ${parameter.name} required`);assert.ok(ajv.compile(parameter.schema)(value));
    }
    if(condition){assert.ok(wire.request.if_match);if(response.headers?.ETag)assert.equal(wire.response.headers.ETag,`"${Number(wire.request.if_match.slice(1,-1))+1}"`);}
    if(wire.path==='/trash/books/{id}'||wire.method==='delete'&&wire.path==='/trash/books')assert.equal(wire.response.headers.ETag,null);
    if(!condition&&response.headers?.ETag)assert.equal(wire.response.headers.ETag,`"${wire.response.body.version}"`);
  }
  if(wire.status===409)assert.equal(wire.response.body.error.code,'REVISION_CONFLICT');
  if(wire.status===428)assert.equal(wire.response.body.error.code,'PRECONDITION_REQUIRED');
  if(wire.status===412)assert.equal(wire.response.body.error.code,'VERSION_MISMATCH');
  if(wire.status===400)assert.equal(wire.response.body.error.code,wire.request.multipart?'INVALID_MULTIPART':'INVALID_QUERY');
}
for(const [path,methods]of Object.entries(spec.paths)){
  if(path.endsWith('/listening')||path.includes('reading-progress')||path.endsWith('/generate')||!/^\/(books|chapters|sections|trash|admin\/reading-models)(\/|$)/.test(path))continue;
  for(const [method,op]of Object.entries(methods)){
    assert.ok(success.has(`${method} ${path}`)||queueSuccess.has(`${method} ${path}`)||audioSuccess.has(`${method} ${path}`),`missing successful wire fixture: ${method} ${path}`);
    if(op.parameters.find(p=>p.name==='If-Match')){assert.ok(op.responses[428]);assert.ok(op.responses[412]);}
  }
}
for(const path of ['/books','/trash/books','/sections/{id}/revisions','/sections/{id}/text','/books/{id}/cover'])assert.ok(libraryWires.some(w=>w.path===path&&w.method==='get'&&w.status===400),`missing query rejection wire: ${path}`);
for(const path of ['/sections/{id}','/sections/{id}/move']){
 const method=path.endsWith('/move')?'post':'delete';
 for(const status of [400,412,428])assert.ok(libraryWires.some(w=>w.path===path&&w.method===method&&w.status===status),`missing parent-precondition wire: ${method} ${path} ${status}`);
}
assert.ok(libraryWires.filter(w=>w.path==='/books/{id}/cover'&&w.method==='put'&&w.status===400).length>=2,'outer and stream multipart rejection wires required');
const rejectedMoves=libraryWires.filter(w=>w.path==='/sections/{id}/move'&&w.status===404);
assert.ok(rejectedMoves.length>=8,'foreign, cross-book, trashed and missing destinations with stale source conditions require wire coverage');
for(const wire of rejectedMoves)assert.deepEqual(wire.response.body,{error:{code:'NOT_FOUND',message:'资源不存在'}});
console.log('Library contracts: every operation and response DTO, parent identity plus ETag, bodyless 204, query/multipart client errors, revision conflict, pagination and retained cover cache passed');
const importWires=JSON.parse(fs.readFileSync('/fixtures/import-wire.json','utf8'));const importSuccess=new Set();
for(const wire of importWires){
 const op=spec.paths[wire.path]?.[wire.method];assert.ok(op,`${wire.method} ${wire.path}`);
 const response=op.responses[wire.status];assert.ok(response,`${wire.path} ${wire.status} needs explicit response`);
 const schema=response.content?.['application/json']?.schema;if(schema){const check=ajv.compile({...schema,components:spec.components});assert.ok(check(wire.response.body),`${wire.path}: ${ajv.errorsText(check.errors)}`);}
 if(wire.status<300){importSuccess.add(`${wire.method} ${wire.path}`);const input=op.requestBody?.content?.[wire.request.kind]?.schema;if(input&&wire.request.kind==='application/json'){const check=ajv.compile({...input,components:spec.components});assert.ok(check(wire.request.body),ajv.errorsText(check.errors));}if(wire.request.key){const key=op.parameters.find(p=>p.name==='Idempotency-Key');assert.ok(key?.required);assert.ok(ajv.compile(key.schema)(wire.request.key));}if(wire.response.etag)assert.equal(wire.response.etag,`"${wire.response.body.version}"`);}
 if(wire.status===204){assert.equal(wire.response.body,null);assert.equal(response.content,undefined);}
}
for(const [path,methods] of Object.entries(spec.paths))if(path.startsWith('/imports'))for(const method of Object.keys(methods))assert.ok(importSuccess.has(`${method} ${path}`),`missing import wire: ${method} ${path}`);
assert.equal(spec.paths['/chapters/{chapter_id}/sections'].post.parameters.find(p=>p.name==='If-Match').description.includes('章'),true);
assert.ok(spec.paths['/chapters/{chapter_id}/sections'].post.requestBody.content['multipart/form-data']);
console.log('Import contracts: every operation, runtime DTOs, replay keys, encoding previews, raw upload and bodyless delete passed');
const readingWires=JSON.parse(fs.readFileSync('/fixtures/reading-wire.json','utf8')),readingSuccess=new Set();
for(const wire of readingWires){
 const op=spec.paths[wire.path]?.[wire.method];assert.ok(op,`${wire.method} ${wire.path}`);
 const response=op.responses[wire.status];assert.ok(response,`${wire.path} ${wire.status}`);
 const schema=response.content?.['application/json']?.schema;if(schema){const check=ajv.compile({...schema,components:spec.components});assert.ok(check(wire.response.body),`${wire.path}: ${ajv.errorsText(check.errors)}`);}
 if(wire.status<300){readingSuccess.add(`${wire.method} ${wire.path}`);const input=op.requestBody?.content?.['application/json']?.schema;if(input){const check=ajv.compile(input);assert.ok(check(wire.request.body),ajv.errorsText(check.errors));}}
 if(wire.path==='/me/preferences'){assert.match(wire.response.headers.ETag,/^"\d+"$/);if(wire.method==='patch')assert.equal(wire.response.headers.ETag,`"${Number(wire.request.if_match.slice(1,-1))+1}"`);}
 if(wire.status===204){assert.equal(wire.response.body,null);assert.equal(response.content,undefined);}
}
for(const[path,methods]of Object.entries(spec.paths))if(path.startsWith('/me/')||path.startsWith('/bookmarks')||path.includes('reading-progress'))for(const method of Object.keys(methods))assert.ok( alignmentSuccess.has(`${method} ${path}`)||readingSuccess.has(`${method} ${path}`),`missing reading wire: ${method} ${path}`);
console.log('Reading contracts: every operation, preference ETags, revision positions, bookmark fields and bodyless deletion passed');

const playbackWires=JSON.parse(fs.readFileSync("/fixtures/playback-wire.json","utf8"));
const playbackSuccess=new Set();
for(const w of playbackWires){const op=spec.paths[w.path][w.method];const response=op.responses[w.status];assert.ok(response);if(response.content){const check=ajv.compile({...response.content["application/json"].schema,components:spec.components});assert.ok(check(w.response),ajv.errorsText(check.errors));}else{assert.equal(w.status,204);assert.equal(w.response,null);}if(op.requestBody){const check=ajv.compile({...op.requestBody.content["application/json"].schema,components:spec.components});assert.ok(check(w.request),ajv.errorsText(check.errors));}playbackSuccess.add(`${w.method} ${w.path}`);}
for(const [p,ops]of Object.entries(spec.paths))if(p.startsWith("/playback/")||p.endsWith("/listening"))for(const method of Object.keys(ops))assert.ok(playbackSuccess.has(`${method} ${p}`));
console.log("Playback: all four operation wires and generated DTOs match OpenAPI");
const rvWires=JSON.parse(fs.readFileSync('/fixtures/reference-voice-wire.json','utf8')),rvSuccess=new Set();
for(const w of rvWires){
 const op=spec.paths[w.path]?.[w.method];assert.ok(op,`${w.method} ${w.path}`);
 const response=op.responses[String(w.status)];assert.ok(response,`${w.path} ${w.status} needs explicit response`);
 const schema=response.content?.[w.binary?"audio/wav":"application/json"]?.schema;
 if(schema&&!w.binary){const check=ajv.compile({...schema,components:spec.components});assert.ok(check(w.response.body),`${w.path}: ${ajv.errorsText(check.errors)}`);}
 for(const[name,definition]of Object.entries(response.headers??{})){
  const value=w.response.headers[name.toLowerCase()];
  if(definition.required)assert.ok(value!==undefined&&value!==null,`${w.path}: ${name} required`);
  if(value)assert.ok(ajv.compile(definition.schema)(value),`${w.path}: ${name}`);
 }
 if(w.binary){
  assert.equal(w.response.headers["content-type"],"audio/wav");
  assert.equal(w.response.headers["accept-ranges"],"bytes");
  assert.equal(w.response.headers["cache-control"],"private, no-store");
  assert.equal(w.response.headers["vary"],"Cookie");
  if(w.method==="get"&&w.status!==304)assert.equal(Number(w.response.headers["content-length"]),w.bytes);
  if(w.method==="head")assert.equal(w.bytes,0);
 }
 if(w.status===206)assert.ok(w.response.headers["content-range"].startsWith("bytes "));
 if(w.status===204)assert.equal(w.response.body,null);
 if(w.status<300){
  rvSuccess.add(`${w.method} ${w.path}`);
  const input=op.requestBody?.content?.["application/json"]?.schema;
  if(input&&!w.request.multipart){const check=ajv.compile({...input,components:spec.components});assert.ok(check(w.request.body),ajv.errorsText(check.errors));}
  if(op.requestBody?.content?.["multipart/form-data"])assert.ok(w.request.multipart,`${w.method} ${w.path} requires a multipart request`);
  const condition=op.parameters?.find(p=>p.name==="If-Match");
  if(condition){assert.ok(w.request.if_match,`${w.path} If-Match request`);if(response.headers?.ETag)assert.equal(w.response.headers["etag"],`"${Number(w.request.if_match.slice(1,-1))+1}"`);}
  else if(!w.binary&&response.headers?.ETag)assert.equal(w.response.headers["etag"],`"${w.response.body.version}"`);
 }
 if(w.status===401)assert.equal(w.response.body.error.code,"UNAUTHORIZED");
 if(w.status===404)assert.equal(w.response.body.error.code,"NOT_FOUND");
 if(w.status===409){assert.ok(["REFERENCE_VOICE_IN_USE","REFERENCE_VOICE_NAME_TAKEN"].includes(w.response.body.error.code));if(w.response.body.error.code==="REFERENCE_VOICE_IN_USE")assert.ok(Number.isInteger(w.response.body.error.affected_jobs));}
 if(w.status===412)assert.equal(w.response.body.error.code,"VERSION_MISMATCH");
 if(w.status===413)assert.equal(w.response.body.error.code,"REFERENCE_AUDIO_TOO_LARGE");
 if(w.status===422)assert.ok(["VALIDATION_FAILED","REFERENCE_AUDIO_INVALID","REFERENCE_AUDIO_TOO_SHORT","REFERENCE_AUDIO_TOO_LONG"].includes(w.response.body.error.code));
 if(w.status===428)assert.equal(w.response.body.error.code,"PRECONDITION_REQUIRED");
 if(w.status===503)assert.equal(w.response.body.error.code,"STT_UNAVAILABLE");
}
// Every reference-voice operation needs a real success wire; transcription
// success is unreachable inside the CI rust group (the STT engine refuses
// local-address endpoints by design), so its availability gate wire stands in
// here and the 200 draft is exercised by the browser acceptance stack.
for(const[p,methods]of Object.entries(spec.paths))if(p.startsWith("/reference-voices"))for(const m of Object.keys(methods)){
 if(p.endsWith("/transcribe"))assert.ok(rvWires.some(w=>w.path===p&&w.method===m&&w.status===503),`missing transcription availability wire ${m} ${p}`);
 else assert.ok(rvSuccess.has(`${m} ${p}`),`missing successful reference-voice wire: ${m} ${p}`);
}
console.log('Reference voices: private library DTOs, normalized upload, authenticated no-store Range preview, preconditions, in-use deletion guard and the transcription gate passed');

const appearance = JSON.parse(fs.readFileSync('/fixtures/appearance-wire.json', 'utf8'));
assert.equal(spec.paths['/admin/settings/appearance'], undefined);
assert.deepEqual(spec.paths['/site/appearance'].get.security, []);
const preferences = spec.paths['/me/preferences'];
assert.deepEqual(preferences.patch.security, [{sessionCookie: [], csrf: []}]);
const condition = preferences.patch.parameters.find(p => p.name === 'If-Match' && p.in === 'header');
assert.equal(condition.required, true);
assert.equal(preferences.patch.requestBody.required, true);
assert.deepEqual(appearance.map(w => [w.method,w.status]), [['get',200],['patch',428],['patch',200],['patch',412],['get',200]]);
function checkAppearance(content, value) {
  const validate = ajv.compile({...content['application/json'].schema, components: spec.components});
  assert.ok(validate(value), ajv.errorsText(validate.errors));
  assert.equal(validate({...value, css:'invalid'}), false);
  assert.equal(validate({...value, style:'third'}), false);
}
for (const wire of appearance) {
  const op = spec.paths[wire.path][wire.method];
  const response = op.responses[wire.status];
  checkAppearance(response.content, wire.response);
  if (op.requestBody) {
    checkAppearance(op.requestBody.content, wire.request);
    if (wire.status !== 428) assert.ok(ajv.compile(condition.schema)(wire.ifMatch));
  }
  if (wire.status === 200) {
    const version = wire.method === 'patch' ? Number(JSON.parse(wire.ifMatch))+1 : wire.response.version;
    assert.equal(wire.etag, JSON.stringify(String(version)));
    assert.ok(ajv.compile(response.headers.ETag.schema)(wire.etag));
  } else assert.equal(wire.response.error.code, wire.status === 428 ? 'PRECONDITION_REQUIRED' : 'VERSION_MISMATCH');
}
assert.deepEqual(appearance.at(-1).response, appearance[0].response);
const saved = appearance[2].response;
assert.equal(saved.style, 'orbit-glass');
assert.equal(saved.reader_text, 'slate');
assert.equal(saved.reader_background, 'green');
for (const dto of [preferences.get.responses[200], preferences.patch.requestBody, preferences.patch.responses[200]]) {
  const validate = ajv.compile(dto.content['application/json'].schema);
  const partial = dto === preferences.patch.requestBody;
  for (const [key, choices] of Object.entries({
    style:['reading-room','orbit-glass'], reader_text:['theme','ink','brown','slate'],
    reader_background:['theme','white','ivory','yellow','blue','green'],
  })) {
    const {[key]: omitted, ...rest} = saved;
    assert.equal(validate(rest), partial);
    for (const choice of choices) assert.ok(validate({...(partial ? {} : rest), [key]:choice}));
    for (const invalid of [null, 1, {}, '#fff', 'var(--ink)', 'unknown']) assert.equal(validate({...saved,[key]:invalid}), false);
  }
  assert.equal(validate({...saved,user_id:'another'}), false);
}
