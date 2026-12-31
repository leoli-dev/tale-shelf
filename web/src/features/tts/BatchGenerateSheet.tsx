import {useAutomaticNarration} from './AutomaticNarration';
import {usePlannerChoice,autoOptions,plannerHeaders,type PlannerVersion,type NarrationOptions} from './PlannerChoice';
import {useQualityConsent,qualityHeaders} from './QualityConsent';
import {generationBodyRef, type openingPoint} from "./generationGesture";
import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError } from "../../api/client";
import { Sheet } from "../../ui/Sheet";
import { Button } from "../../ui/Button";
import { Banner } from "../../ui/Banner";
import {VoiceSource,useVoiceSource,versionHeader,type Selection} from './VoiceSource';
import {uncertainWrite} from './preset-selection';
import {batchChunkCount,batchPreview,batchSubmitted} from "./batch-data";
import { json, message, text as textView, type Api } from "../library/data";
import "./GenerateSheet.css";
import "./BatchGenerateSheet.css";
import { Segmented } from "../../ui/Segmented";
import type { Book } from "../library/data";
import type { components } from "../../api/schema";
import { batchChars, batchTime, exclusions } from "./batch-copy";
import {FactoryOptionsEditor} from './FactoryOptionsEditor';
import {factoryDiagnosticMessage,factoryOptionDraft,factoryParameters,type FactoryDiagnostic,type FactoryOptions} from './factory';
import {FactoryDiagnosticNotice} from './FactoryDiagnosticNotice';
import type {Options} from './types';
export type BatchScope = components["schemas"]["BatchInput"]["scope"];
type Preview = components["schemas"]["BatchPreview"];
type Submitted = components["schemas"]["BatchSubmitted"];
import { DemoGenerations } from "./DemoGenerations";
import { DemoNotice } from "./DemoProvider";
type AttemptPayload = Selection & NarrationOptions & {scope:BatchScope;skip_existing:boolean;options?:FactoryOptions};
export function BatchGenerateSheet({
  opening,
  api,
  book,
  initialScope,
  selectedIds,
  onReselect,
  onClose,
  onQueued,
}: {
  api: Api;
  book: Book;
  initialScope: BatchScope;
  opening?: ReturnType<typeof openingPoint>;
  selectedIds: string[];
  onReselect: () => void;
  onClose: () => void;
  onQueued: (result: Submitted) => void;
}) {
  const bookId = book.id;
  const [attachGuard] = useState(() => generationBodyRef(opening));
  const [scope, setScope] = useState<BatchScope>(initialScope),
    [skip, setSkip] = useState(true),
    [preview, setPreview] = useState<Preview | null>(null),
    [previewError, setPreviewError] = useState(""),
    [previewFor,setPreviewFor]=useState(""),
    [previewRetry, setPreviewRetry] = useState(0);
  const [attempt,setAttempt]=useState<{payload:AttemptPayload;key:string;quality?:number;planner:PlannerVersion;version:number;preview:Preview}|null>(null);
  const [busy,setBusy]=useState(false),[error,setError]=useState(""),[needsRefresh,setNeedsRefresh]=useState(false);
  const [partialBatchId,setPartialBatchId]=useState('');
  const [diagnostic,setDiagnostic]=useState<FactoryDiagnostic|undefined>(undefined);
  const [diagnosticText,setDiagnosticText]=useState<{sectionId:string;revisionId:string;text:string}|null>(null);

  const key=useRef({body:"",key:""}),alive=useRef(true),writing=useRef(false),operation=useRef<AbortController|null>(null);
  const locked=busy||!!attempt,picker=useVoiceSource(api,bookId,locked);
  const factory=picker.factory;
  useEffect(() => {
    if (scope.kind === "chapter" && !book.chapters.some(chapter => chapter.id === scope.chapter_id)) {
      const first = book.chapters[0];
      setScope(first ? {kind: "chapter", chapter_id: first.id} : {kind: "book"});
    }
  }, [book.chapters, scope]);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      operation.current?.abort();
    };
  }, []);
  const scopeValid = scope.kind !== "chapter" || book.chapters.some(chapter => chapter.id === scope.chapter_id);
  const planner=usePlannerChoice(picker,{api});
  const optionModel=factory?picker.model:undefined;
  const optionKey=optionModel?`${optionModel.model_id}:${JSON.stringify(optionModel.default_options??{})}:${JSON.stringify(optionModel.option_schema)}`:'';
  const [optionState,setOptionState]=useState<{key:string;value:Options}>({key:'',value:{}});
  const optionDraft=optionModel?(optionState.key===optionKey?optionState.value:factoryOptionDraft(optionModel)):{};
  const parsed=optionModel?factoryParameters(optionModel.option_schema,optionDraft):{options:{},errors:{}};
  const optionsValid=Object.keys(parsed.errors).length===0;
  function changeOptions(value:Options){setOptionState({key:optionKey,value});setError("");setDiagnostic(undefined);}
  const base=useMemo(()=>picker.payload&&scopeValid&&!planner.invalid&&(!factory||optionsValid)
    ?{scope,...picker.payload,skip_existing:skip,...(factory?{options:parsed.options}:{}),...planner.extra}
    :null,[picker.payload,scope,scopeValid,planner.invalid,factory,optionsValid,skip,parsed.options,planner.extra]);
  const payload=base as AttemptPayload|null;
  const serialized=JSON.stringify(payload),signature=serialized+picker.configuration+':'+picker.version+':'+planner.version;
  const auto=useAutomaticNarration({api,locked,policy:planner.policy,scope:planner.narration?JSON.stringify([bookId,signature]):'',preview:previewFor===signature?preview:null});
  const quality=useQualityConsent(api,preview&&previewFor===signature&&preview.will_queue?JSON.stringify([bookId,signature,preview.will_queue,preview.total_chars]):'',`本批范围内每节（预计 ${preview?.will_queue??0} 节）`,locked,!auto.active&&!factory&&!!base);
  useEffect(()=>{if(!attempt){setError("");setDiagnostic(undefined);}},[signature,optionKey,factory]);
  useEffect(()=>{
    if(!diagnostic?.section_id||!['text','readings','breaks'].includes(diagnostic.field)){setDiagnosticText(null);return;}
    const sectionId=diagnostic.section_id,revisionId=diagnostic.revision_id;
    let active=true;
    void api.request('/sections/{id}/text',{pathParams:{id:sectionId},...(revisionId?{query:{revision_id:revisionId}}:{})})
      .then(raw=>{if(!active)return;const v=textView(raw);setDiagnosticText({sectionId,revisionId:v.revision_id,text:v.text});})
      .catch(()=>{if(active)setDiagnosticText(null);});
    return ()=>{active=false;};
  },[api,diagnostic]);
  useEffect(() => {
    const abort = new AbortController();
    setPreview(null);
    setPreviewError("");
    if (!payload || attempt) return;
    const timer = setTimeout(() => {
      void api
        .request("/books/{id}/generate-batch/preview", {
          method: "POST",
          pathParams: { id: bookId },
          ...json(payload),
          headers:{...json(payload).headers,...versionHeader(payload,picker.version!),...plannerHeaders(planner.version)},
          signal: abort.signal,
        })
        .then(batchPreview)
        .then((v) => {
          if (!abort.signal.aborted) {setPreview(v);setPreviewFor(signature);setDiagnostic(undefined);}
        })
        .catch((e) => {
          if (!abort.signal.aborted) {
            const validationDiagnostic=e instanceof ApiError?e.diagnostic:undefined;
            setDiagnostic(validationDiagnostic);
            setPreviewError(e instanceof ApiError&&validationDiagnostic?factoryDiagnosticMessage(validationDiagnostic):message(e));
          }
        });
    }, 300);
    return () => {
      clearTimeout(timer);
      abort.abort();
    };
  }, [api, bookId, signature, previewRetry]);

  function refreshVersions(){
    if(busy)return;
    setNeedsRefresh(false);setError("");setDiagnostic(undefined);setAttempt(null);key.current={body:"",key:""};
    picker.reload();setPreviewRetry(n=>n+1);
  }
  async function submit() {
    if(writing.current||!attempt&&(auto.invalid||!payload||!preview||previewFor!==signature||!preview.will_queue))return;
    writing.current=true;setBusy(true);setError("");setNeedsRefresh(false);
    const abort=new AbortController();operation.current=abort;
    let admitted=attempt;
    try {
      if(!admitted){
        const version=await picker.confirm(abort.signal);
        if(!alive.current||abort.signal.aborted)return;
        const body=JSON.stringify([bookId,signature,quality.version,auto.grant]);
        if(key.current.body!==body)key.current={body,key:crypto.randomUUID()};
        admitted={payload:auto.grant?{...payload!,...autoOptions(planner.version,auto.grant)}:payload!,key:key.current.key,version,planner:planner.version,quality:quality.version,preview:preview!};setAttempt(admitted);
      }
      if(!alive.current||abort.signal.aborted)return;
      const result=batchSubmitted(await api.request("/books/{id}/generate-batch",{
        method:"POST",pathParams:{id:bookId},...json(admitted.payload),signal:abort.signal,
        headers:{"Content-Type":"application/json","Idempotency-Key":admitted.key,...versionHeader(admitted.payload,admitted.version),...(admitted.payload.options?{}:{...qualityHeaders(admitted.quality),...plannerHeaders(admitted.planner)})}
      }));
      if(alive.current&&!abort.signal.aborted)onQueued(result);
    }catch(e){if(alive.current&&!abort.signal.aborted){
      // The server persists this 4xx for the original key. A new explicit
      // submission after re-preview must not replay the partial result.
      if(admitted&&e instanceof ApiError&&e.kind==='http'&&e.batchId&&e.status&&e.status>=400&&e.status<500){
        setPartialBatchId(e.batchId);
        key.current={body:'',key:''};
      }
      const conflict=e instanceof ApiError&&(e.status===412||e.code==='VERSION_MISMATCH');
      const validationDiagnostic=e instanceof ApiError?e.diagnostic:undefined;
      setDiagnostic(validationDiagnostic);
      if(validationDiagnostic){setAttempt(null);quality.reset();auto.reset();setPreview(null);setPreviewFor('');setPreviewRetry(n=>n+1);}
      else if(!admitted||!uncertainWrite(e)){setAttempt(null);quality.reset();auto.reset();if(e instanceof ApiError){setPreview(null);setPreviewFor('');picker.reload();setPreviewRetry(n=>n+1);}}
      if(conflict){setNeedsRefresh(true);setError('批次参数或声音版本已更新，已重新统计；请核对预览后再次提交。');}
      else setError(admitted&&uncertainWrite(e)?"入队结果尚未确认，请重试确认。":validationDiagnostic?factoryDiagnosticMessage(validationDiagnostic):message(e));
    }}finally{writing.current=false;if(alive.current)setBusy(false);}
  }
  const diagnosticSectionLabel=diagnostic?.section_id
    ? book.chapters.map(chapter=>{
        const section=chapter.sections.find(item=>item.id===diagnostic.section_id);
        return section?`${chapter.title} · ${section.title}`:'';
      }).find(Boolean)
    : undefined;
  const locatedText=diagnostic&&diagnosticText&&diagnosticText.sectionId===diagnostic.section_id
    &&(!diagnostic.revision_id||diagnosticText.revisionId===diagnostic.revision_id)
    ? diagnosticText.text
    : null;
  const disabled=busy||(!attempt&&(auto.invalid||!preview||!!previewError||previewFor!==signature||preview.will_queue===0||!payload||(factory&&!optionsValid)));
  return (
    <DemoGenerations>
      <Sheet
        open
        onClose={onClose}
        closeDisabled={busy}
        title="批量生成"
        subtitle={book.title}
        subtitleKind="book"
        wide
        sheet
        className="generate-sheet batch-sheet"
      >
        <div className="body" ref={attachGuard}>
          <DemoNotice />
          {diagnostic&&<FactoryDiagnosticNotice diagnostic={diagnostic} sectionLabel={diagnosticSectionLabel} text={locatedText}/>}
          <fieldset disabled={locked}>
            <span className="p0-label">范围</span>
            <div className="bt-scope">
              <Segmented
                label="范围"
                value={scope.kind}
                options={[
                  { value: "book", label: "整书" },
                  { value: "chapter", label: "一章", disabled: !book.chapters.length, title: "这本书还没有章" },
                  {
                    value: "sections",
                    label: "选中的节",
                    disabled: !selectedIds.length,
                    title: "先在书页勾选节",
                  },
                ]}
                onChange={(kind) => {
                  if (kind === "book") setScope({ kind });
                  else if (kind === "chapter") {
                    const first = book.chapters[0];
                    if (first) setScope({ kind, chapter_id: first.id });
                  }
                  else setScope({ kind, section_ids: selectedIds });
                }}
              />
              {scope.kind === "book" ? (
                <p className="bt-scope-line">
                  全书 {book.chapters.length} 章　
                  {book.chapters.reduce((n, c) => n + c.sections.length, 0)}{" "}
                  节　
                  {batchChars(
                    book.chapters
                      .flatMap((c) => c.sections)
                      .reduce((n, s) => n + s.char_count, 0),
                  )}
                </p>
              ) : scope.kind === "chapter" ? (
                <select
                  className="p0-select"
                  aria-label="选择章"
                  value={scope.chapter_id}
                  onChange={(e) =>
                    setScope({ kind: "chapter", chapter_id: e.target.value })
                  }
                >
                  {book.chapters.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.title}（{c.sections.length} 节）
                    </option>
                  ))}
                </select>
              ) : (
                <p className="bt-scope-line">
                  <span>
                    已选 {selectedIds.length} 节　
                    {book.chapters
                      .map((c) => ({
                        c,
                        n: c.sections.filter((s) => selectedIds.includes(s.id))
                          .length,
                      }))
                      .filter((x) => x.n)
                      .map((x) => x.c.title + " " + x.n + " 节")
                      .join("、")}
                  </span>
                  <button type="button" className="bt-link" onClick={onReselect}>重新选择</button>
                </p>
              )}
              {!selectedIds.length && (
                <p className="p0-help">
                  要生成部分节，先在书页点「选择节」勾选。
                </p>
              )}
            </div>
          </fieldset>
          {partialBatchId&&<Banner kind="warn">部分任务已加入生成队列，后续任务未能入队。请在「生成队列」核对批次 {partialBatchId}，确认剩余范围后再提交。再次提交会新建批次。</Banner>}
          {error&&<Banner kind="warn">{error}{needsRefresh&&<Button disabled={busy} onClick={refreshVersions}>重新读取声音与统计</Button>}</Banner>}
          <VoiceSource source={picker}/>
          {factory&&<>
            {optionModel&&<FactoryOptionsEditor schema={optionModel.option_schema} value={optionDraft} onChange={changeOptions} errors={parsed.errors} disabled={locked} inherited={optionModel.default_options}/>}
            <p className="p0-help">批量使用同一组模型、语速和质检上限；逐节读音和停顿请在单节生成中设置。未设置的英文单词、缩写、数字和时间日期会按原文直接朗读。修改参数后会重新统计，旧预览不会用于入队。</p>
          </>}
          <label className="p0-check">
            <input
              type="checkbox"
              checked={skip}
              disabled={locked}
              onChange={(e) => setSkip(e.target.checked)}
            />
            跳过已有当前版本音频的节
          </label>
          <p className="p0-help bt-indent">
            当前正文已有任意声音版本的节不再排队。声音、参数和分句设置都相同的在途任务不会重复排队。
          </p>
          {!factory&&<>{planner.control}{auto.control}{!auto.active&&!quality.disabled&&quality.control}{!auto.active&&quality.available&&quality.version===undefined&&<p className="p0-help">不勾选也可以生成音频。</p>}</>}
        </div>
        <div className="foot">
          <BatchSummary
            preview={attempt?.preview??(previewFor===signature?preview:null)}
            error={previewError && diagnostic
              ? factoryDiagnosticMessage(diagnostic, {sectionLabel: diagnosticSectionLabel})
              : previewError || picker.error}
            unavailable={!attempt&&!picker.error&&!picker.reading&&!payload}
            unavailableCopy={factory&&!optionsValid?'请先修正模型参数后再统计。':undefined}
            reading={!attempt&&picker.reading}
            retry={() => {picker.reload();setPreviewRetry((n) => n + 1);}}
          />
          <Button
            variant="primary"
            disabled={disabled}
            aria-busy={busy}
            title={
              disabled
                ? auto.invalid
                  ? "请先核对智能优化授权"
                  : factory&&!optionsValid
                    ? "请先修正模型参数"
                  : preview?.will_queue === 0
                  ? "没有需要排队的节"
                  : "先完成统计"
                : undefined
            }
            onClick={() => void submit()}
          >
            {busy ? "正在加入生成队列…" : attempt?"重试确认入队":auto.active?"加入智能优化队列":"加入生成队列"}
          </Button>
          {attempt&&!busy&&<Button onClick={()=>{setAttempt(null);quality.reset();auto.reset();setError("");setNeedsRefresh(false);key.current={body:"",key:""};setPreviewRetry(n=>n+1);}}>重新选择</Button>}
          <p>排队后可以在「生成队列」里整批暂停、继续、取消或重试失败。</p>
        </div>
      </Sheet>
    </DemoGenerations>
  );
}

function BatchSummary({
  preview: p,
  error,
  unavailable,
  unavailableCopy,
  reading,
  retry,
}: {
  preview: Preview | null;
  error: string;
  unavailable: boolean;
  unavailableCopy?: string;
  reading: boolean;
  retry: () => void;
}) {
  let main = "正在统计要排队的节…",
    sub = "",
    detail = "",
    warn = false;
  if (unavailable) {
    main = unavailableCopy ?? "请选择可用的声音后统计。";
    sub = unavailableCopy ? "修正后会自动重新统计要排队的节。" : "使用参考声音时，请同时选择模型和录音。";
    warn = true;
  } else if (reading) {
    main = "正在读取声音…";
  } else if (error) {
    main = "没能统计要排队的节";
    sub = error;
    warn = true;
  } else if (p) {
    detail = exclusions(p);
    if (!p.will_queue) {
      warn = true;
      if (!p.already_queued && !p.skipped) {
        main = "这个范围还没有节，没有需要排队的节";
        sub = "先在书页添加节，再来生成音频。";
      } else if (!p.already_queued) {
        main = "这些节都已有当前版本音频，没有需要排队的节";
        sub = "取消勾选「跳过已有当前版本音频的节」可以再生成一版。";
        detail = "";
      } else if (!p.skipped) {
        main = "这些节都已在生成队列中，没有需要排队的节";
        sub = "同一声音和参数的任务已在排队或生成，不会重复排队。";
        detail = "";
      } else {
        main = "没有需要排队的节";
        sub =
          "取消勾选「跳过已有当前版本音频的节」可以为这 " +
          p.skipped +
          " 节再生成一版。";
      }
    } else {
      const chunks = batchChunkCount(p.will_queue);
      main =
        "将为 " +
        p.will_queue +
        " 节排队" +
        (chunks > 1 ? "（自动分 " + chunks + " 批写入，每批最多 2,000 节）" : "") +
        "，共" +
        batchChars(p.total_chars, true);
      sub =
        p.eta_seconds === null
          ? "这个来源还没有速度数据，暂不估算时长。"
          : "预计" + batchTime(p.eta_seconds) + "全部完成";
    }
  }
  return (
    <div
      className={"bt-summary" + (warn ? " warn" : !p ? " loading" : "")}
      role="status"
      aria-live="polite"
    >
      <b>{main}</b>
      {detail && <span className="ex">{detail}</span>}
      {sub && (
        <span>
          {sub}
          {error && <button type="button" className="bt-link" onClick={retry}>重试</button>}
          {p && !p.will_queue && !p.skipped && !!p.already_queued && (
            <a href="/queue">查看生成队列</a>
          )}
        </span>
      )}
    </div>
  );
}
