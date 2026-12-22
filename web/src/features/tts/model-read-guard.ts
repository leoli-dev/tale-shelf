// A metadata read cannot replace a successful local write, nor a newer read.
export function createModelReadGuard(){
 let revision=0,read=0;
 return {
  begin(){return {revision,read:++read};},
  saved(){revision++;},
  accepts(token:{revision:number;read:number}){return token.revision===revision&&token.read===read;},
 };
}
