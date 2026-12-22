// Load the real, CSS-importing view components in Node's component tests.
import {readFile} from 'node:fs/promises';
import ts from 'typescript';
export async function resolve(specifier,context,next){
 try{return await next(specifier,context);}catch(error){
  if(specifier.startsWith('.')&&!/\.[a-z]+$/i.test(specifier)){
   for(const extension of ['.tsx','.ts'])try{return await next(specifier+extension,context);}catch{}
  }
  throw error;
 }
}
export async function load(url,context,next){
 if(url.endsWith('.css'))return {format:'module',source:'',shortCircuit:true};
 if(url.endsWith('.tsx'))return {format:'module',shortCircuit:true,source:ts.transpileModule(await readFile(new URL(url),'utf8'),{compilerOptions:{module:ts.ModuleKind.ESNext,target:ts.ScriptTarget.ES2022,jsx:ts.JsxEmit.ReactJSX}}).outputText};
 return next(url,context);
}
