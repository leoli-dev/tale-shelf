import {ApiError} from '../../api/client';
import {json,type Api} from '../../features/library/data';
import {validServiceUrl} from '../../features/tts/reading-ai';

const route='/pronunciations';
export const detectorEndpoint=(base:string)=>base+route;

// Only interpret new input. Never reroute a stored connection (or its key)
// just because an administrator opens the form to update another field.
export function detectorAddress(input:string,saved?:string){
  if(!validServiceUrl(input))return {base:input};
  const url=new URL(input);
  const originOnly=url.pathname==='/';
  if(input===saved)return {base:input,suggestV1:originOnly};
  if(originOnly)return {base:url.origin+'/v1'};
  if(url.pathname.endsWith(route)){
    return {base:url.origin+url.pathname.slice(0,-route.length).replace(/\/+$/,'')};
  }
  return {base:input};
}

const messages={
  WORKFLOW_CONNECT:'TaleShelf 服务器无法连接 HanziFlow。请检查服务和端口，并确认防火墙允许服务器的出口 IP。',
  READING_AI_REQUEST:'HanziFlow 未接受请求。请核对接口路径，标准地址以 /v1/pronunciations 结尾。',
  READING_AI_AUTH:'HanziFlow 拒绝访问。请核对服务器 IP 白名单和密钥设置。',
  READING_AI_TIMEOUT:'HanziFlow 响应超时。请检查服务负载或调高请求超时。',
  READING_AI_LIMIT:'HanziFlow 繁忙或已限流，请稍后再试。',
  READING_AI_FORMAT:'HanziFlow 响应格式不符。请检查发音检测接口是否返回对齐结果和拼音列表。',
  READING_AI_OFFLINE:'未收到完整的 HanziFlow 响应。请检查接口路径和服务状态。',
};

export async function testDetectorConnection(api:Api,version:number,signal:AbortSignal){
  try{
    const result=await api.request('/admin/speech-workflow/test/{target}',{
      method:'POST',signal,authorizationFeedback:'caller',pathParams:{target:'hanziflow'},...json({consent:true},version),
    }) as {message:string;latency_ms:number};
    if(typeof result?.message!=='string'||!Number.isSafeInteger(result.latency_ms)||result.latency_ms<0)throw Error('invalid test');
    return 'HanziFlow 已连通 · '+result.message+'，耗时 '+result.latency_ms+' 毫秒';
  }catch(e){
    if(e instanceof ApiError&&e.code&&Object.hasOwn(messages,e.code)){
      throw new ApiError(e.kind,messages[e.code as keyof typeof messages],e.status,e.code,e.retryable);
    }
    throw e;
  }
}
