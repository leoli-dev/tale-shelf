import './AlignmentFeedback.css';

export function AlignmentFeedback({id,copy,notice,warn=false,busy=false}:{id?:string;copy:string;notice?:string;warn?:boolean;busy?:boolean}){
 const [title,...body]=copy.split('；');
 return <div id={id} className={`alignment-feedback${warn?' warn':''}`} role="status" aria-live="polite" aria-busy={busy}><b>{title}</b>{body.length>0&&<p>{body.join('；')}</p>}{notice&&<p>{notice}</p>}</div>;
}
