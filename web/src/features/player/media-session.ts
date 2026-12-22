export function clearMediaSession(){
 if(!('mediaSession' in navigator))return;
 const m=navigator.mediaSession;m.metadata=null;
 for(const name of ['play','pause','seekbackward','seekforward','previoustrack','nexttrack','seekto'] as MediaSessionAction[])try{m.setActionHandler(name,null);}catch{/* Optional platform support. */}
 try{m.playbackState='none';m.setPositionState();}catch{/* Optional platform support. */}
}
export function installMediaSession(title:string,book:string,cover:string|null,actions:{play:()=>void;pause:()=>void;seek:(n:number,fast?:boolean)=>void;back:()=>void;forward:()=>void;previous:()=>void;next:()=>void}){
 clearMediaSession();if(!('mediaSession' in navigator))return;
 const m=navigator.mediaSession;
 try{m.metadata=new MediaMetadata({title,album:book,artist:book,artwork:cover?[{src:cover}]:[]});}catch{/* Optional platform support. */}
 const ios=/iPad|iPhone|iPod/.test(navigator.userAgent)||navigator.platform==='MacIntel'&&navigator.maxTouchPoints>1;
 const handlers:Partial<Record<MediaSessionAction,MediaSessionActionHandler>>={play:actions.play,pause:actions.pause,seekbackward:actions.back,seekforward:actions.forward,...(ios?{}:{previoustrack:actions.previous,nexttrack:actions.next}),seekto:d=>{if(d.seekTime!==undefined)actions.seek(d.seekTime,d.fastSeek);}};
 for(const [name,fn] of Object.entries(handlers))try{m.setActionHandler(name as MediaSessionAction,fn!);}catch{/* Optional platform support. */}
}
export function mediaPosition(position:number,duration:number,rate:number,playing:boolean){
 if(!('mediaSession' in navigator))return;
 try{navigator.mediaSession.playbackState=playing?'playing':'paused';if(Number.isFinite(duration)&&duration>0&&Number.isFinite(position)&&Number.isFinite(rate)&&rate>0)navigator.mediaSession.setPositionState({position:Math.max(0,Math.min(position,duration)),duration,playbackRate:rate});}catch{/* Optional platform support. */}
}
