export type SourceFile = { name:string;size:number;webkitRelativePath:string };
export type PlanFile<T extends SourceFile=File>={source:T;rel_path:string;title:string;byte_size:number;sha256?:string};
export type PlanChapter<T extends SourceFile=File>={path:string;title:string;files:PlanFile<T>[]};
export type FolderPlan<T extends SourceFile=File>={book_title:string;chapters:PlanChapter<T>[];skipped:{path:string;reason:string}[]};
/** 数字段按任意长度的整数比较，其余文本按码点比较。 */
export function naturalCompare(a:string,b:string):number {
 const aa=a.match(/\d+|\D+/gu)??[],bb=b.match(/\d+|\D+/gu)??[];
 for(let i=0;i<Math.min(aa.length,bb.length);i++) {
  const x=aa[i],y=bb[i];
  if(/^\d+$/.test(x)&&/^\d+$/.test(y)){const n=BigInt(x),m=BigInt(y);if(n!==m)return n<m?-1:1;}
  else {const xx=Array.from(x),yy=Array.from(y);for(let j=0;j<Math.min(xx.length,yy.length);j++){const n=xx[j].codePointAt(0)!,m=yy[j].codePointAt(0)!;if(n!==m)return n-m;}if(xx.length!==yy.length)return xx.length-yy.length;}
 }
 return aa.length-bb.length;
}
export function stripOrdinal(value:string):string {return value.replace(/^\d+[_\-. 、]+/u,'')||value;}
export function folderPlan<T extends SourceFile>(files:readonly T[],options:{stripChapters?:boolean;stripSections?:boolean}={}):FolderPlan<T>{
 const plan:FolderPlan<T>={book_title:'',chapters:[],skipped:[]};const groups=new Map<string,PlanChapter<T>>();
 for(const source of files){
  const raw=source.webkitRelativePath||source.name,parts=raw.split('/');
  if(!plan.book_title)plan.book_title=parts.length>1?parts[0]:'导入的书';
  const rel=parts.length>1?parts.slice(1):parts;
  const reason=parts.some(p=>p.startsWith('.')||p==='__MACOSX')?'隐藏文件':
   ['thumbs.db','desktop.ini'].includes(source.name.toLowerCase())||source.name.includes(':Zone.Identifier')?'系统文件':
   !/\.txt$/i.test(source.name)?'不是 TXT':source.size===0?'0 字节':
   parts.some(p=>!p||p==='..'||p.includes('\\'))?'路径无效':undefined;
  if(reason){plan.skipped.push({path:rel.join('/'),reason});continue;}
  const path=rel.slice(0,-1).join('/');let group=groups.get(path);
  if(!group){let name=path?path.split('/').join(' / '):'未分章';if(options.stripChapters&&path)name=stripOrdinal(name);group={path,title:name,files:[]};groups.set(path,group);}
  const title=source.name.replace(/\.txt$/i,'');group.files.push({source,rel_path:rel.join('/'),title:options.stripSections?stripOrdinal(title):title,byte_size:source.size});
 }
 plan.chapters=[...groups.values()].sort((a,b)=>a.path===''?-1:b.path===''?1:naturalCompare(a.path,b.path));
 for(const c of plan.chapters)c.files.sort((a,b)=>naturalCompare(a.source.name,b.source.name));
 return plan;
}
export function moveItem<T>(items:readonly T[],from:number,to:number):T[]{const next=[...items];if(from<0||from>=items.length||to<0||to>=items.length)return next;const [item]=next.splice(from,1);next.splice(to,0,item);return next;}
export async function hashFiles<T extends SourceFile & Blob>(plan:FolderPlan<T>,current=()=>true):Promise<FolderPlan<T>> {
 const chapters:PlanChapter<T>[]=[];
 for(const chapter of plan.chapters){const files:PlanFile<T>[]=[];for(const file of chapter.files){
  if(!current())throw new DOMException('Cancelled','AbortError');
  const bytes=await file.source.arrayBuffer();if(!current())throw new DOMException('Cancelled','AbortError');
  const hash=await crypto.subtle.digest('SHA-256',bytes);if(!current())throw new DOMException('Cancelled','AbortError');
  files.push({...file,sha256:Array.from(new Uint8Array(hash),b=>b.toString(16).padStart(2,'0')).join('')});
  await new Promise(resolve=>setTimeout(resolve,0));
 }chapters.push({...chapter,files});}return {...plan,chapters};
}
