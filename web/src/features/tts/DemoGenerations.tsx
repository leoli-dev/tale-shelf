import {createContext,useContext,useRef,type ReactNode} from 'react';
import {createDemoGenerationState} from './demo-state';
import type {DemoClip} from './DemoProvider';
type Generation=ReturnType<typeof createDemoGenerationState>;
const Context=createContext<Map<string,Generation>|null>(null);
export function DemoGenerations({children}:{children:ReactNode}){
 const states=useRef(new Map<string,Generation>());
 return <Context.Provider value={states.current}>{children}</Context.Provider>;
}
export function useDemoGeneration(identity:string,initial:DemoClip|null|undefined){
 const states=useContext(Context);if(!states)return undefined;
 let state=states.get(identity);if(!state){state=createDemoGenerationState(initial);states.set(identity,state);}
 return state;
}
