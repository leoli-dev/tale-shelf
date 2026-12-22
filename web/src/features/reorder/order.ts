export type Group = {id:string;items:string[]};
export function reorder(ids: string[], id: string, position: number) {
 const result=ids.filter(value=>value!==id);
 if(result.length===ids.length)return ids.slice();
 result.splice(Math.max(0,Math.min(position,result.length)),0,id);return result;
}
export function move(groups: Group[], id: string, target: string, position: number): Group[] {
 if(!groups.some(g=>g.items.includes(id))||!groups.some(g=>g.id===target))return groups.map(g=>({...g,items:g.items.slice()}));
 return groups.map(g=>{const items=g.items.filter(x=>x!==id);if(g.id===target)items.splice(Math.max(0,Math.min(position,items.length)),0,id);return {...g,items};});
}
export function step(groups:Group[],id:string,delta:number):Group[] {
 const gi=groups.findIndex(g=>g.items.includes(id));if(gi<0)return groups;
 const at=groups[gi].items.indexOf(id),next=at+delta;
 if(next<0&&gi>0)return move(groups,id,groups[gi-1].id,groups[gi-1].items.length);
 if(next>=groups[gi].items.length&&gi<groups.length-1)return move(groups,id,groups[gi+1].id,0);
 return move(groups,id,groups[gi].id,next);
}
