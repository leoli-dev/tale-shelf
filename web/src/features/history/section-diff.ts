export type DiffParagraph={text:string;number:number};
// Bounded prefix/suffix comparison of paragraph contents. Like the reader,
// an empty or trailing line is a paragraph; no quadratic memory is needed.
export function paragraphDiff(original:string,replacement:string){
 const before=original.split('\n'),after=replacement.split('\n');
 let start=0,end=0;
 while(start<before.length&&start<after.length&&before[start]===after[start])start++;
 while(end<before.length-start&&end<after.length-start&&before[before.length-1-end]===after[after.length-1-end])end++;
 const rows=(values:string[],from:number,to:number):DiffParagraph[]=>values.slice(from,to).map((text,i)=>({text,number:from+i+1}));
 const removed=rows(before,start,before.length-end),added=rows(after,start,after.length-end);
 return{leading:rows(after,0,start),removed,added,trailing:rows(after,after.length-end,after.length),changedCount:Math.max(removed.length,added.length)};
}
