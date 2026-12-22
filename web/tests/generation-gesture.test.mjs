import test from 'node:test';
import assert from 'node:assert/strict';
import {guardGeneration, openingPoint} from '../src/features/tts/generationGesture.ts';

function sheet() {
  const dataset = {siteStyle:'orbit-glass'};
  const dialog = Object.assign(new EventTarget(), {ownerDocument:{documentElement:{dataset}}});
  const submit = {matches:selector=>selector.includes('.foot button')};
  const option = {matches:()=>false};
  const opening = openingPoint({detail:1, clientX:195, clientY:781, timeStamp:100});
  const close = guardGeneration(dialog, opening);
  function emit(type, target=submit, time=200, extra={}) {
    dialog.closest = () => target;
    const event = new Event(type, {cancelable:true});
    Object.defineProperty(event,'timeStamp',{value:time});
    return dialog.dispatchEvent(Object.assign(event, {clientX:195, clientY:781, pointerId:1, button:0, isPrimary:true, detail:1, ...extra}));
  }
  function tap(time, target=submit, duration=70, extra={}) {
    emit('pointerdown',target,time,extra);
    emit('pointerup',target,time+duration,extra);
    return emit('click',target,time+duration,extra);
  }
  return {emit, tap, option, submit, dataset, close, dialog};
}

test('repeated opener taps never confirm, including long release and continued bursts',()=>{
  const {tap,submit}=sheet();
  for(const time of [116,200,480,710])assert.equal(tap(time,submit,70,{clientX:199}),false);
  assert.equal(tap(840,submit,800),false);
  assert.equal(tap(1800),true);
  assert.equal(sheet().tap(160,submit,70,{clientY:740}),true);
});

test('revealed presets require a press on the same option, valid early selection allows immediate confirmation',()=>{
  const {tap,emit,option,submit}=sheet();
  emit('pointerdown',null);
  emit('pointerup',null);
  assert.equal(emit('click',option),false);
  emit('pointerdown',option);
  emit('pointerup',option);
  assert.equal(emit('click',submit),false);
  assert.equal(tap(220,option),true);
  assert.equal(tap(330),true);
});

test('cancellation, drag out and back, or a changed style invalidate a generation gesture',()=>{
  const {emit,submit,dataset}=sheet();
  for(const action of ['pointercancel','pointermove','flip']){
    emit('pointerdown',submit,900);
    if(action==='flip')dataset.siteStyle='reading-room';
    else emit(action,submit,930,{clientX:220});
    emit('pointerup',submit,990);
    assert.equal(emit('click',submit,990),false);
  }
});

test('held activation keys do not repeat into a sheet, native keyboard and assistive clicks still work',()=>{
  const {emit,close}=sheet();
  for(const key of ['Enter',' '])assert.equal(emit('keydown',null,110,{key,repeat:true}),false);
  assert.equal(emit('keydown',null,150,{key:'Tab',repeat:true}),true);
  assert.equal(emit('click',undefined,175,{detail:0}),true);
  close();
  assert.equal(emit('keydown',null,200,{key:'Enter',repeat:true}),true);
});

test('a batch preview becoming ready between the opener and a repeat is not consent',()=>{
  const {tap}=sheet();
  assert.equal(tap(463),false);
  assert.equal(tap(1000),true);
});

test('the book default checkbox cannot inherit a repeat on tablet layouts',()=>{
  const {tap}=sheet();
  const check={matches:selector=>selector.includes('.p0-check')};
  assert.equal(tap(220,check),false);
  assert.equal(tap(950,check),true);
});

test('a validated checkbox label activation also admits its native input click',()=>{
  const {emit,tap,dialog}=sheet();
  // The bubbling input click resolves to the same label as the text click.
  dialog.matches=selector=>selector.includes('.p0-check');
  assert.equal(tap(210,dialog),false);
  assert.equal(emit('click',dialog),false);
  assert.equal(tap(900,dialog),true);
  assert.equal(emit('click',dialog,970),true);
});
