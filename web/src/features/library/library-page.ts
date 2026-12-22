import {list,type Summary} from './data.ts';
export function libraryPage(value:unknown){
 const page=list<Summary>(value),total=(value as {total?:unknown}).total;
 if(!Number.isSafeInteger(total)||Number(total)<page.items.length)throw Error('列表读取失败，请重新加载。');
 return {...page,total:Number(total)};
}
// Mutable title/activity keys can cross a cursor. Retain first-seen positions,
// update their data, and never render the same identity twice.
export function mergeBooks(previous:Summary[],incoming:Summary[]){
 const merged=new Map(previous.map(item=>[item.id,item]));
 for(const item of incoming)merged.set(item.id,item);
 return [...merged.values()];
}
