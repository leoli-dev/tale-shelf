const key='taleshelf:player-minimized';
let fallback=false;
let unsaved=false;

// One device preference; restricted storage still survives a dock remount.
export function readDockMinimized(){
 if(unsaved)return fallback;
 try{const value=localStorage.getItem(key);if(value!==null)fallback=value==='true';}catch{}
 return fallback;
}
export function saveDockMinimized(value:boolean){
 fallback=value;
 try{localStorage.setItem(key,String(value));unsaved=false;}catch{unsaved=true;}
}
