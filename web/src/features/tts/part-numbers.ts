export function partNumbers(parts:number[]){
  const sorted=[...parts].sort((a,b)=>a-b);
  const ranges:string[]=[];
  for(let i=0;i<sorted.length;i++){
    const start=sorted[i];
    while(sorted[i+1]===sorted[i]+1)i++;
    ranges.push(start===sorted[i]?String(start):start+'–'+sorted[i]);
  }
  return ranges.join('、');
}
