import {matchPattern} from '../../route-patterns.ts';

export type TrailItem={label:string;href?:string;kind?:'book'|'group'};
export type TrailData={bookTitle?:string;chapterTitle?:string;sectionTitle?:string;providerName?:string;targetBookId?:string};
/** 页面数据加载期间仍可使用已知的路由名称。 */
export function buildTrail(path:string,data:TrailData={}):TrailItem[]{
 const route=matchPattern(path.split('?')[0]);
 if(!route)return [{label:'找不到这个页面'}];
 const {key,params}=route,library={label:'书库',href:'/library'};
 const bookId=params.bookId??data.targetBookId;
 const book:TrailItem={label:data.bookTitle??'书页',href:`/books/${bookId}`,kind:'book'};
 const chapter:TrailItem={label:data.chapterTitle??'章',href:`/books/${bookId}/chapters/${params.chapterId}`};
 let items:TrailItem[];
 if(key==='book'||key==='section'||key==='add-section'){
  items=[library,book];
  if(params.chapterId)items.push(chapter);
  if(key==='section')items.push({label:data.sectionTitle??'节阅读'});
  if(key==='add-section')items.push({label:'添加一节'});
 }else if(key==='import-new'||key==='import-review')items=[library,...bookId?[book]:[],{label:'导入文件夹'}];
 else if(['users','resources','backups','providers','provider'].includes(key))items=[{label:'管理',kind:'group'},...key==='provider'?[{label:'语音合成',href:'/admin/providers#synthesis'},{label:data.providerName??'来源详情'}]:[{label:route.title}]];
 else items=[{label:route.title}];
 return items.map((item,index)=>index===items.length-1?{...item,href:undefined}:item);
}
export function mobileTrail(items:TrailItem[],bookReturn?:string){
 return {current:items.at(-1),back:bookReturn??items.slice(0,-1).reverse().find(item=>item.href)?.href};
}
