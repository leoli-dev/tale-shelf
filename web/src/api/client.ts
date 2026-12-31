import type { paths } from './schema';
import type { SessionContext } from './session';
import {factoryDiagnosticMessage,parseFactoryDiagnostic,type FactoryDiagnostic} from './diagnostic.ts';

const problemMessages={
  BATCH_CONTROL_BUSY:'该批次正在处理其他操作，请稍后重试。',
  BATCH_ORDER_BUSY:'批量任务正在加入队列，请稍后再调整顺序。',
  IMPORT_REPLACEMENTS_UNCONFIRMED:'需要替换的符号已变化，请重新核对后再确认。',
  WORKFLOW_CONNECT:'TaleShelf 服务器无法连接所选服务，请检查地址、端口和访问权限。',
  WORKFLOW_INVALID:'工作流配置不可用，请核对当前服务和授权范围。',
  CONNECTION_CHANGED:'更换地址后请重新输入密钥。',
  CONNECTION_EXISTS:'该服务已配置，请编辑已有的连接。',
  STT_TEST:'识别服务未返回有效的词级时间戳。',
  READING_AI_KEY_REQUIRED:'请先填写所选服务的 API 密钥。',
  READING_AI_BUSY:'有注音请求正在处理，请稍后再试。',
  READING_AI_FORMAT:'服务返回的数据不完整，请检查模型和输出上限。',
  READING_AI_AUTH:'服务拒绝了请求，请检查 API 密钥和项目权限。',
  READING_AI_OFFLINE:'无法连接所选服务，请检查服务器网络。',
  READING_AI_TIMEOUT:'注音服务响应超时，本次请求仍可能计费。',
  READING_AI_LIMIT:'注音服务已限流或可用额度不足。',
  READING_AI_REQUEST:'请检查模型 ID，并确认模型支持 Chat Completions 和结构化输出。',
  PRESET_NAME_TAKEN:"这个预设名称已经存在。",BATCH_NOTHING_TO_QUEUE:"没有需要排队的节",BATCH_LIMIT_EXCEEDED:"中文实验分句一次最多 32 节",BATCH_ADMISSION_IN_PROGRESS:"这本书已有批量任务正在加入队列，请稍候完成后再试。",TOO_MANY_PREVIEWS:"已有 5 段试听在生成，请稍候再试。",JOB_EXISTS:"已在队列中",NO_CHANGE:'内容没有变化',SECTION_TOO_LARGE:'每节正文不能超过五十万字',FILE_TOO_LARGE:'TXT 文件不能超过 5 MiB',INVALID_ENCODING:'所选编码无法读取这个文件，请选择其他编码',CONTENT_MISMATCH:'内容与选择的文件不一致',IMPORT_INCOMPLETE:'还有文件没有就绪',REDECODE_UNAVAILABLE:'请重新上传文件，或跳过这个文件',PAYLOAD_TOO_LARGE:'上传内容过大',PASSWORD_CHANGE_REQUIRED:'请先修改密码。',CSRF_INVALID:'会话已更新，请重新操作。',LAST_ADMIN:'必须保留一个启用的管理员。',USERNAME_EXISTS:'用户名已存在。',INVALID_CREDENTIALS:'用户名或密码错误。',VALIDATION_FAILED:'请检查输入内容。',VERSION_MISMATCH:'资料已更新，请刷新后重试。',REFERENCE_VOICE_NAME_TAKEN:'这个参考声音名称已经存在。',REFERENCE_VOICE_IN_USE:'仍有生成任务在使用这个参考声音。',REFERENCE_AUDIO_TOO_LARGE:'参考语音不能超过 50 MB。',REFERENCE_AUDIO_INVALID:'无法识别这个音频文件，请上传有效的 WAV、MP3、M4A 或 FLAC 音频。',REFERENCE_AUDIO_TOO_SHORT:'参考语音太短，请上传至少 3 秒的音频。',REFERENCE_AUDIO_TOO_LONG:'参考语音太长，请上传不超过 5 分钟的音频。',REFERENCE_VOICE_UNAVAILABLE:'参考语音存储暂不可用，请重试上传。',REFERENCE_VOICE_NOT_FOUND:'找不到参考声音，请重新选择本人的录音。',CLONE_MODEL_UNAVAILABLE:'个人声音模型未开放或已停用，请重新选择或联系管理员。',REFERENCE_VOICE_CHANGED:'参考声音内容已变化，请恢复原录音、语言和逐字稿，或取消后重新生成。',REFERENCE_VOICE_UNSUPPORTED:'所选生成来源不支持参考声音。',REFERENCE_VOICE_INELIGIBLE:'参考声音时长不满足所选生成来源的克隆要求。',STT_UNAVAILABLE:'语音识别暂不可用，可先手动输入参考文本。',FACTORY_CONFIG_TOO_LARGE:'本节的读音和停顿配置超过 16 MiB 上限，请减少规则后重试。',FACTORY_SECTION_INVALID:'本节内容不符合整节生成要求，请按位置提示修改后重试。',PROVIDER_IN_USE:'来源还有未完成或待清理的任务，请先在生成队列中处理。',KEYRING_UNAVAILABLE:'密钥存储暂时不可用。'} as const;
type KnownCode = keyof typeof problemMessages;
/** 运行时接口可能返回生成的枚举联合类型尚未收录的新值。 */
export function knownEnum<T extends string>(value: unknown, allowed: readonly T[]): T | undefined {
  return typeof value === 'string' && allowed.includes(value as T) ? value as T : undefined;
}
export class ApiError extends Error {
  jobId?:string;
  batchId?:string;
  affectedJobs?:number;
  fieldErrors:Record<string,string>={};
  verifiedProblem = false;
  diagnostic?: FactoryDiagnostic;
  /**
   * 服务端提供的脱敏错误提示，内容为后端预置的处理建议，不含用户输入。
   * 页面可优先于通用错误码映射展示该提示。
   */
  detail?:string;
  readonly kind: 'network' | 'http' | 'invalid-response' | 'missing-csrf' | 'stale-session';
  readonly status?: number;
  readonly code?: KnownCode;
  readonly retryable?: boolean;
  constructor(kind: ApiError['kind'], message: string, status?: number, code?: KnownCode, retryable?: boolean, detail?: string) {
    super(message); this.name = 'ApiError'; this.kind = kind; this.status = status; this.code = code; this.retryable = retryable; this.detail = detail;
  }
}

/** 仅在明确鉴权失败时使当前身份失效。 */
export function isSessionFailure(error: unknown): boolean {
  if (typeof error !== 'object' || error === null || !('status' in error)) return false;
  return error.status === 401 || (error.status === 403 && 'code' in error &&
    (error.code === 'CSRF_INVALID' || error.code === 'PASSWORD_CHANGE_REQUIRED'));
}

function errorFor(status: number, body: unknown): ApiError {
  body = typeof body === 'object' && body !== null && 'error' in body ? body.error : undefined;
  const batchId=typeof body==='object'&&body!==null&&'batch_id' in body&&typeof body.batch_id==='string'&&body.batch_id.trim()?body.batch_id:undefined;
  const code = typeof body === 'object' && body !== null && 'code' in body ? body.code : undefined;
  const retryable = typeof body === 'object' && body !== null && 'retryable' in body && typeof body.retryable === 'boolean' ? body.retryable : undefined;
  // Backend problem messages are fixed, sanitized literals; keep one as
  // actionable detail for pages that render it next to the code mapping.
  const detail = typeof body === 'object' && body !== null && 'message' in body && typeof body.message === 'string' && body.message ? body.message.slice(0, 300) : undefined;
  if (typeof code === 'string' && Object.hasOwn(problemMessages, code)) {
    const known = code as keyof typeof problemMessages;
    // Only recognized local validation messages may replace the generic
    // mapping. Never use an arbitrary provider detail as the primary text.
    const localMessages:Partial<Record<KnownCode,string[]>>={
      REFERENCE_VOICE_UNSUPPORTED:['该模型不支持参考声音，请更换模型。'],
      REFERENCE_VOICE_INELIGIBLE:[
        'Qwen 克隆需要与录音一致的逐字稿。请为参考声音补充逐字稿，或改用其他可用预设或模型。',
        '此参考声音的远端档案不支持当前模型，请更换参考声音或预设。',
        '参考声音不符合所选整节来源的要求：需要中文、3 至 30 秒并填写逐字稿。',
        '参考声音的逐字稿为空，请修改参考声音的逐字稿后重试。',
        '参考声音的逐字稿超过 2000 字，请缩短后重试。',
        '参考声音的逐字稿包含不可见的控制字符，请删除该位置字符后重试。',
        '参考声音的逐字稿包含不支持的保留符号，请删除该符号后重试。'
      ],
      VALIDATION_FAILED:[
        'VoxCPM2 可能将分块开头的半角括注当作指令。请换用其他模型，原文未修改。',
        'VoiceStudio 生成参数无效，请检查当前模型支持的参数及取值范围。',
        '所选生成语言暂无试听文本，仍可正常生成章节。',
        '当前模型不支持所选生成语言。请修改预设或选择其他模型，参考音频的语言仅用于建档。',
        'VoiceStudio 生成参数无效，请检查当前模型的语速和风格说明或重新选择预设。'
      ]
    };
    const diagnostic=parseFactoryDiagnostic(typeof body==='object'&&body!==null&&'diagnostic' in body?body.diagnostic:undefined);
    const message=diagnostic&&(known==='FACTORY_SECTION_INVALID'||known==='REFERENCE_VOICE_INELIGIBLE')
      ?factoryDiagnosticMessage(diagnostic)
      :detail&&localMessages[known]?.includes(detail)?detail:problemMessages[known];
    const safeDetail=known==='FACTORY_SECTION_INVALID'||diagnostic&&known==='REFERENCE_VOICE_INELIGIBLE'?undefined:detail;
    const error=new ApiError('http', message, status, known, retryable, safeDetail);
    if(diagnostic)error.diagnostic=diagnostic;
    if(known==="JOB_EXISTS"&&typeof body==="object"&&body!==null&&"job_id" in body&&typeof body.job_id==="string")error.jobId=body.job_id;
    error.batchId=batchId;
    if(known==="REFERENCE_VOICE_IN_USE"&&typeof body==="object"&&body!==null&&"affected_jobs" in body&&typeof body.affected_jobs==="number"&&Number.isSafeInteger(body.affected_jobs))error.affectedJobs=body.affected_jobs;
    if((status===422&&known==='VALIDATION_FAILED'||status===409&&known==='PRESET_NAME_TAKEN')&&typeof body==='object'&&body!==null&&'field_errors' in body&&Array.isArray(body.field_errors)){
      const fields:Record<string,string>=Object.create(null);
      for(const item of body.field_errors.slice(0,32)){if(item&&typeof item==='object'&&typeof item.key==='string'&&/^[a-zA-Z0-9_]{1,80}$/.test(item.key)&&typeof item.message==='string'&&Array.from(item.message).length<=300)fields[item.key]=item.message;}
      error.fieldErrors=fields;
    }
    return error;
  }
  const message = status === 401 ? '请重新登录。' : status === 403 ? '没有权限执行此操作。' :
    status === 404 ? '找不到请求的内容。' : status === 429 ? '请求过于频繁，请稍后再试。' : '请求未完成，请稍后再试。';
  const error=new ApiError('http', message, status, undefined, retryable);
  error.batchId=batchId;
  return error;
}

type RequestOptions = { keepalive?: boolean; authorizationFeedback?: 'caller'; method?: 'GET' | 'HEAD' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'; headers?: HeadersInit; body?: BodyInit; signal?: AbortSignal; pathParams?: Record<string, string>; query?: Record<string, string> };
/** 返回 `unknown`。调用方必须先校验不可信的成功响应 JSON，再使用生成的数据类型。 */
export function createApiClient(session: SessionContext, origin = window.location.origin, fetcher: typeof fetch = fetch,
  scope?: { current: () => boolean; expire: () => void; recheck?: () => Promise<void>; denied?: () => void }) {
  function assertCurrent() {
    if (scope && !scope.current()) throw new ApiError('stale-session', '会话已更新，请重新操作。');
  }
  async function requestWithMeta(path: keyof paths, options: RequestOptions = {}): Promise<{ body: unknown; etag: string | null; status: number; headers: Headers }> {
      if (!path.startsWith('/') || path.startsWith('//') || path.includes('\\')) throw new TypeError('Invalid API path');
      const resolved = path.replace(/\{([^}]+)\}/g, (_, name: string) => {
        const value = options.pathParams?.[name];
        if (!value || value === '.' || value === '..') throw new TypeError('Missing or invalid API path parameter');
        return encodeURIComponent(value);
      });
      const url = new URL(`/api/v1${resolved}`, origin);
      if (url.origin !== origin || !url.pathname.startsWith('/api/v1/')) throw new TypeError('Invalid API path');
      for (const [key, value] of Object.entries(options.query ?? {})) url.searchParams.set(key, value);
      const method = options.method ?? 'GET';
      const headers = new Headers(options.headers);
      headers.delete('X-CSRF-Token');
      assertCurrent();
      const write = !['GET', 'HEAD'].includes(method);
      if (write || (path !== '/auth/session' && path !== '/health/live')) {
        const token = session.getCsrf();
        if (!token && (write || scope)) throw new ApiError('missing-csrf', '会话已过期，请重新操作。');
        if (token) headers.set('X-CSRF-Token', token);
      }
      let response: Response;
      try {
        response = await fetcher(url, { method, headers, body: options.body, signal: options.signal, keepalive: options.keepalive, credentials: 'same-origin', redirect: 'error', cache: 'no-store' });
      } catch {
        assertCurrent();
        throw new ApiError('network', '无法连接服务器，请检查网络。');
      }
      assertCurrent();
      if (!response.ok) {
        let body: unknown;
        if (response.headers.get('content-type')?.toLowerCase().includes('json')) {
          try { body = await response.json(); } catch { /* Use a safe status fallback. */ }
        }
        assertCurrent();
        const error = errorFor(response.status, body);
        if (isSessionFailure(error)) scope?.expire();
        else if (response.status === 403 && scope && options.authorizationFeedback !== 'caller') {
          if (method === 'HEAD') {
            await scope.recheck?.();
            assertCurrent();
          }
          scope.denied?.();
        }
        throw error;
      }
      if (response.status === 204 || method === 'HEAD') return { body: undefined, etag: response.headers.get('ETag'), status: response.status, headers: response.headers };
      if (!response.headers.get('content-type')?.toLowerCase().includes('json')) throw new ApiError('invalid-response', '服务器返回了无法识别的响应。', response.status);
      let body: unknown;
      try { body = await response.json(); } catch { assertCurrent(); throw new ApiError('invalid-response', '服务器返回了无法识别的响应。', response.status); }
      assertCurrent();
      return { body, etag: response.headers.get('ETag'), status: response.status, headers: response.headers };
  }
  return {
    requestWithMeta,
    async request(path: keyof paths, options: RequestOptions = {}): Promise<unknown> {
      const result = await requestWithMeta(path, options);
      assertCurrent();
      return result.body;
    },
  };
}
