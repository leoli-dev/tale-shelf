import {test} from 'node:test';
import assert from 'node:assert/strict';
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {register} from 'node:module';
import {fixture} from './quality-fixture.mjs';

register('./tsx-hooks.mjs',import.meta.url);
const {JobCard}=await import('../src/features/tts/JobCard.tsx');
const {QualityHost}=await import('../src/features/tts/QualityReport.tsx');

test('section cards distinguish completed synthesis awaiting review from manual pause',()=>{
 const {jobs,api}=fixture();
 const job={...jobs.find(j=>j.id==='review'),chunks_done:16,chunks_total:16,eta_seconds:null};
 const render=overrides=>renderToStaticMarkup(React.createElement(QualityHost,{api},
  React.createElement(JobCard,{job:{...job,...overrides},busy:false,act:()=>{}})));
 const review=render({});
 assert.match(review,/合成完成，待复核/);
 assert.match(review,/待试听复核/);
 assert.doesNotMatch(review,/尚无速度数据|继续/);
 const paused=render({quality:null,chunks_done:5,eta_seconds:90});
 assert.match(paused,/已暂停/);
 assert.match(paused,/继续/);
 assert.doesNotMatch(paused,/预计|合成完成/);
 assert.match(render({status:'running',quality:null,chunks_done:5,eta_seconds:90}),/预计 2 分钟/);
});

test('failed tasks keep the model visible and collapse provider diagnostics',()=>{
 const {jobs}=fixture();
 const job={...jobs[0],model_display_name:'Qwen3-TTS',quality:null,status:'failed',error_message:'Qwen3-TTS reached its generation budget before confirmed completion.'};
 const html=renderToStaticMarkup(React.createElement(JobCard,{job,busy:false,act:()=>{}}));
 assert.match(html,/<b>Qwen3-TTS<\/b>/);
 assert.match(html,/<details class="job-error"><summary>超出生成上限，建议缩短文本<\/summary><p>Qwen3-TTS reached/);
 assert.match(html,/重试/);
});

test('Qwen generation limit uses the same summary for localized worker errors',()=>{
 const {jobs}=fixture();
 const job={...jobs[0],model_display_name:'Qwen3-TTS',quality:null,status:'failed',error_message:'Qwen3-TTS 在朗读完成前已达到生成上限。'};
 const html=renderToStaticMarkup(React.createElement(JobCard,{job,busy:false,act:()=>{}}));
 assert.match(html,/<summary>超出生成上限，建议缩短文本<\/summary>/);
});
