use super::*;
use crate::tts::reading_ai::tests::SERVER;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};

fn long_source() -> String {
    format!(
        "{}山河，{}",
        "春夏秋冬".repeat(3040),
        "风".repeat(61_003 - 12163)
    )
}
const LINE: &str = "银行门口，妹妹打开了手里的书。";
const SEED_ANCHOR: &str = "银行银行银行银行银行银行银行银行银行银行";
const PARTICLE_LINE: &str = "她轻轻地走过草地，四下静悄悄。";
const PAIR_LINE: &str = "银行门口，妹妹重新称了称书包的重量。";
const TRADITIONAL_LINE: &str = "早上6:05，書店門口，銀行經理撐起一把傘。";
const VERIFY_LINE: &str = "同事校对完原稿，把信交给我。";
const PRICE_LINE: &str = "她走到门口，发现票价又涨了15%。";
const SPLIT_LINE: &str = "今天的雨很轻，几片树叶落到草地上。";
const HEADER: &[&str] = &["cosy-zh-v2"];
const GENERIC: &[&str] = &["vs-zh-v2"];
mod shared;
mod workflow;
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Clean,
    ParallelChecks,
    Smart(usize),
    SmartOverlap,
    SmartFailure,
    SmartRetry,
    SmartLease,
    SmartCancel,
    BlockedOriginal { fail: bool },
    SmartRevoke,
    DetectorFailure,
    OverlapSplit,
    Pace,
    Silent,
    WeakEvidence,
    MissingWords,
    FixedWords,
    Multiple,
    Long,
    LongBatch,
    LongSeed,
    LimitReached,
    RetakeLimit,
    UnavailableRetake,
    Repair,
    Phrasing,
    PhrasingTie,
    Pronounce,
    Persistent,
    TwoReadings,
    Traditional,
    PriceRetake(&'static str),
    VerifyReading(&'static str),
    Particle,
    ParticleTie,
    ParticleOnce,
    Unsure,
    PauseVote,
    Disagree,
    LastTakeWins,
    Pause,
    Revoke,
    Cancel,
    Malformed,
    Split,
    Lease,
}

// Optional wall-clock run for the 469-part fixture. The speech peer takes
// real time to produce each 5.28 s clip. Local detectors have independent delays.
async fn paced_peer(mode: Mode, millis: u64) {
    if matches!(mode, Mode::Smart(n) if n>=96) {
        tokio::time::sleep(std::time::Duration::from_millis(millis / 50)).await;
    }
    if mode == Mode::Pace && std::env::var_os("TALESHELF_TEST_REALTIME").is_some() {
        tokio::time::sleep(std::time::Duration::from_millis(millis)).await;
    }
}
fn smart_line(i: usize) -> String {
    format!(
        "{}{LINE}天色渐渐暗了。",
        char::from_u32(0x4e00 + i as u32).unwrap()
    )
}

struct CancelRace {
    started: tokio::sync::Barrier,
    return_checks: tokio::sync::Barrier,
    return_speech: tokio::sync::Notify,
}

struct Trial {
    race: Option<Arc<CancelRace>>,
    measured: Arc<tokio::sync::Notify>,
    peak: Arc<AtomicUsize>,
    f: Fixture,
    h: fixes::Http,
    url: SocketAddr,
    profile: String,
    section: String,
    input: Value,
    header: &'static [&'static str],
    tts: Arc<StdMutex<Vec<Value>>>,
    calls: Arc<StdMutex<Vec<String>>>,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Trial {
    fn drop(&mut self) {
        self.server.abort()
    }
}
impl Trial {
    async fn setup(mode: Mode, limit: i64) -> Self {
        Self::engine(mode, limit, "cosyvoice").await
    }

    async fn engine(mode: Mode, limit: i64, model: &'static str) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = listener.local_addr().unwrap();
        let particle = matches!(
            mode,
            Mode::Particle | Mode::ParticleTie | Mode::ParticleOnce
        );
        let source = if matches!(mode, Mode::Long) {
            long_source()
        } else if mode == Mode::LongBatch {
            format!("{}山河，{}", "春夏秋冬".repeat(3040), "风".repeat(235))
        } else if mode == Mode::LongSeed {
            format!("她在听音乐。{}{SEED_ANCHOR}", " ".repeat(12160 - 6))
        } else if matches!(
            mode,
            Mode::Smart(_)
                | Mode::SmartOverlap
                | Mode::SmartFailure
                | Mode::SmartRetry
                | Mode::SmartLease
                | Mode::SmartCancel
                | Mode::BlockedOriginal { .. }
                | Mode::SmartRevoke
        ) {
            let n = if let Mode::Smart(n) = mode { n } else { 8 };
            // Preserve paragraph gaps so the long fixture crosses 12,160
            // scalars and avoids the legacy 128-packet compact plan.
            (0..n).map(smart_line).collect::<Vec<_>>().join("\n\n\n\n")
        } else if mode == Mode::Pace {
            (0..469)
                .map(|i| format!("{}。", "风".repeat(24 + usize::from(i < 205))))
                .collect::<Vec<_>>()
                .join("\n")
        } else if mode == Mode::OverlapSplit {
            let line = "今天的风很轻，几片树叶落到草地上。\n";
            format!("{line}{SPLIT_LINE}\n{}", line.repeat(6))
        } else if matches!(mode, Mode::ParallelChecks | Mode::DetectorFailure) {
            "今天的风很轻，几片树叶落到草地上。\n".repeat(8)
        } else if mode == Mode::Multiple {
            "早晨，孩子们沿着河边的小路慢慢往前走。风吹过树叶，远处传来几声清脆的鸟鸣。".repeat(5)
        } else if particle {
            String::from(PARTICLE_LINE)
        } else if mode == Mode::TwoReadings {
            String::from(PAIR_LINE)
        } else if mode == Mode::Traditional {
            String::from(TRADITIONAL_LINE)
        } else if matches!(mode, Mode::PriceRetake(_)) {
            String::from(PRICE_LINE)
        } else if matches!(mode, Mode::VerifyReading(_)) {
            String::from(VERIFY_LINE)
        } else {
            LINE.to_owned()
        };
        let (f, section, old) =
            studio_model_job(&format!("http://{url}"), &source, "named", false, 10, model).await;
        f.control(&old, "pause").await;
        let h = fixes::Http::new(&f).await;
        let id = uuid::Uuid::new_v4();
        let envelope = tts::secrets::encrypt(
            &ensure_test_keyring(),
            id,
            "reading-ai",
            "synthetic-auto-test",
        )
        .unwrap();
        let profile = id.to_string();
        sqlx::query("INSERT INTO reading_models(id,name,model,secret_envelope,enabled,shared,version,timeout_seconds,max_output_tokens,repair_limit)
        VALUES(?,'测试','test-text',?,1,1,1,15,1536,?)").bind(&profile).bind(envelope).bind(limit).execute(&f.w.pool).await.unwrap();
        let (preset, rev): (String, String) =
            sqlx::query_as("SELECT preset_id,section_revision_id FROM tts_jobs WHERE id=?")
                .bind(&old)
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        let grant =
            json!({"profile_id":profile,"profile_version":1,"scope_token":rev,"consent":true});
        let (header, input) = if model == "cosyvoice" {
            (
                HEADER,
                json!({"preset_id":preset,"cosy_seed":123,"cosy_auto":grant}),
            )
        } else {
            (GENERIC, json!({"preset_id":preset,"narration_auto":grant}))
        };
        let calls = Arc::new(StdMutex::new(Vec::new()));
        let tts = Arc::new(StdMutex::new(Vec::new()));
        let seen = tts.clone();
        let asr_inputs = tts.clone();
        let first = sine_mp3(
            if mode == Mode::Silent { 0. } else { 410. },
            if mode == Mode::Pace {
                5.28
            } else if mode == Mode::Multiple {
                14.
            } else if matches!(mode, Mode::Long | Mode::LongBatch) {
                10.
            } else {
                2.2
            },
        )
        .await;
        let alt = if mode == Mode::Silent {
            first.clone()
        } else {
            sine_mp3(570., if mode == Mode::Pace { 5.28 } else { 2.2 }).await
        };
        let last = if matches!(
            mode,
            Mode::Persistent | Mode::TwoReadings | Mode::LastTakeWins
        ) || particle
        {
            sine_mp3(720., 2.2).await
        } else {
            alt.clone()
        };
        let original = first.clone();
        let next = alt.clone();
        let chat = calls.clone();
        let planning_pool = f.w.pool.clone();
        let asr = calls.clone();
        let judge = calls.clone();
        let counter = Arc::new(AtomicUsize::new(0));
        let pool = f.w.pool.clone();
        let recognition = Arc::new(tokio::sync::Barrier::new(2));
        let phones = recognition.clone();
        let overlap = Arc::new(tokio::sync::Barrier::new(2));
        let speech_check = overlap.clone();
        let asr_control = pool.clone();
        let measured = Arc::new(tokio::sync::Notify::new());
        let ready = measured.clone();
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let max_posts = peak.clone();
        let race = matches!(mode, Mode::BlockedOriginal { .. }).then(|| {
            Arc::new(CancelRace {
                started: tokio::sync::Barrier::new(4),
                return_checks: tokio::sync::Barrier::new(3),
                return_speech: tokio::sync::Notify::new(),
            })
        });
        let speech_race = race.clone();
        let tone_race = race.clone();
        let asr_race = race.clone();
        let profiles = Arc::new(AtomicUsize::new(0));
        let app=Router::new()
      .route("/profiles",post(move || {
          let n = profiles.fetch_add(1, Ordering::SeqCst);
          async move { Json(json!({"id":format!("private-{n}")})) }
      }))
      .route("/v1/pronunciations",post(move |headers:HeaderMap,body:axum::body::Bytes|{
         let phones = phones.clone();
         let race = tone_race.clone();
         async move{
         if let Some(race) = race {
             race.started.wait().await;
             race.return_checks.wait().await;
         }
         paced_peer(mode, 1500).await;
         if matches!(mode, Mode::ParallelChecks | Mode::SmartOverlap) {
             tokio::time::timeout(std::time::Duration::from_secs(5),phones.wait()).await.unwrap();
         }
         assert!(!headers.contains_key("authorization")&&!headers.contains_key("cookie"));
         assert!(body.windows(4).any(|w|w==b"RIFF"));
         assert!(!body.windows(LINE.len()).any(|b| b==LINE.as_bytes()));
         Json(json!({"aligned":true,"pinyin":["ni3","hao3"]}))
      }}))
      .route("/v1/audio/speech",post(move|Json(v):Json<Value>|{
          use axum::response::IntoResponse;
          assert_eq!(v["model"],model);
          let missing_voice = v["voice"] == "private-0" && v["input"] == smart_line(1);
          let split = mode == Mode::OverlapSplit && v["input"] == SPLIT_LINE;
          let speech_check = speech_check.clone();
          let race = speech_race.clone();
          let active = active.clone();
          let max_posts = max_posts.clone();
          let (n,bytes)={let mut x=seen.lock().unwrap();x.push(v);(x.len(),if x.len()==1||mode==Mode::Multiple||mode==Mode::LongBatch||(mode==Mode::Long && !(513..=546).contains(&x.len())){first.clone()}else if x.len()==2{alt.clone()}else{last.clone()})};
          async move{
             max_posts.fetch_max(active.fetch_add(1,Ordering::SeqCst)+1, Ordering::SeqCst);
             if let Some(race) = race.filter(|_| n == 2) {
                 race.started.wait().await;
                 race.return_speech.notified().await;
             }
             paced_peer(mode, 5280).await;
             if matches!(mode, Mode::ParallelChecks | Mode::SmartOverlap) && n==2 {
                 tokio::time::timeout(std::time::Duration::from_secs(5),speech_check.wait()).await.unwrap();
             }
             active.fetch_sub(1,Ordering::SeqCst);
             if matches!(mode, Mode::UnavailableRetake | Mode::BlockedOriginal { fail: true }) && n==2 {
                return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
             }
             if missing_voice {
                 return (axum::http::StatusCode::NOT_FOUND,Json(json!({"error":{"code":"voice_not_found"}}))).into_response()
             }
             if (mode==Mode::LimitReached && n==1) || (mode==Mode::RetakeLimit && n==2) || split {
                 return (axum::http::StatusCode::BAD_REQUEST,Json(json!({"error":{"code":"qwen_generation_budget_exhausted"}}))).into_response()
             }
             ([("content-type","audio/mpeg")],bytes).into_response()
          }
      }))
      .route("/v1/chat/completions",post(move|headers:HeaderMap, Json(v):Json<Value>|{
          assert_eq!(headers["authorization"],"Bearer synthetic-auto-test");
          let route=v["model"].as_str().unwrap_or_default();
          let local=route.starts_with("local-");
          let input=v["messages"][1]["content"].as_str().unwrap();
          let compare=route=="local-judge"&&input.contains("\"versions\"")||
              v["response_format"]["json_schema"]["name"]=="narration_choice";
          if local {
              assert!(v.get("store").is_none()&&v.get("response_format").is_none());
              assert_eq!(v["max_tokens"],if compare{512}else{1536});
              assert!(v["messages"][0]["content"].as_str().unwrap().contains("JSON Schema"));
          } else {assert_eq!(v["store"],false);}
          chat.lock().unwrap().push(if compare{"compare"}else if local {route} else {"text"}.to_owned());
          let pause=matches!(mode,Mode::Long|Mode::LongSeed) && chat.lock().unwrap().len()==1;
          let db=planning_pool.clone();
          let plan=if compare {
              let data:Value=serde_json::from_str(input).unwrap();
              let versions=data["versions"].as_array().unwrap();
              assert!((2..=3).contains(&versions.len()));
              assert!(data["passage"].is_string());
              assert!(!["fingerprint","file_path","synthetic-auto-test","audio","base64","api_key","http:"].iter().any(|key|input.contains(key)));
              for (i,t) in versions.iter().enumerate(){
                  assert_eq!(t["version"],i+1);
                  assert_eq!(t["transcript"],"exact");
                  assert!(t["signal"]["duration_ms"].as_i64().is_some());
                  assert!(t["signal"]["longest_gap_ms"].as_i64().is_some());
                  assert!(t["signal"]["characters_per_second"].is_number());
                  if local {assert!(t["tones"]["compared"].is_number());}
                  if mode!=Mode::Malformed {assert_eq!(t["analysis"]["fault"],"uncertain");}
              }
              if mode==Mode::Malformed {json!({"winner":1000})} else {json!({"winner":versions.len()})}
          }else if matches!(mode,Mode::Long|Mode::LongBatch)&&v["response_format"]["json_schema"]["name"]!="reading_evidence" {
              let request:Value=serde_json::from_str(v["messages"][1]["content"].as_str().unwrap()).unwrap();
              let text=request["text"].as_str().unwrap();
              let first=if mode==Mode::Long {pause} else {chat.lock().unwrap().len()<=2};
              if mode==Mode::Long {
                  let offset=(chat.lock().unwrap().len()-1)*12160;
                  assert_eq!(text,long_source().chars().skip(offset).take(12160).collect::<String>());
              }else {assert_eq!(text,if first { "春夏秋冬".repeat(3040) } else { format!("山河，{}", "风".repeat(235)) });}
              if mode==Mode::Long {
                  json!({"readings":[],"protect":["山河"],"break_after":["山河，"]})
              } else if route=="annotation-test" {
                  json!({"readings":[]})
              } else {
                  json!({"protect":["山河"],"break_after":["山河，"]})
              }
          }else if route=="local-layout" {
              json!({"protect":["银行"],"break_after":["银行门口，"]})
          }else if route=="local-reading"{
              json!({"readings":[{"phrase":"银行","character":"行","pinyin":"hang2"}]})
          }else if v["response_format"]["json_schema"]["name"]=="reading_evidence"||route=="local-judge"{
              assert!(v["messages"][1]["content"].as_str().unwrap().contains("evidence"));
              assert!(matches!(route,"analysis-test"|"local-judge"));
              json!({"fault":if mode==Mode::Clean{"clean"}else{"uncertain"},"confidence":"high","phrase":"","character":"","pinyin":""})
          }else if model=="cosyvoice" {
              json!({"readings":[{"phrase":"银行","character":"行","pinyin":"hang2"}],"protect":[],"break_after":[]})
          } else {
              assert_eq!(v["response_format"]["json_schema"]["name"],"mandarin_phrasing");
              json!({"protect":["银行","不存在","[bad]"],"break_after":["银行门口，"]})
          };
          async move{
            if pause {sqlx::query("UPDATE tts_jobs SET control='pause' WHERE status='running'").execute(&db).await.unwrap();}
            Json(json!({"choices":[{"message":{"role":"assistant","content":plan.to_string()},"finish_reason":"stop"}]}))}
      }))
      .route("/v1/audio/transcriptions",post(move|body:axum::body::Bytes|{
          assert!(!body.windows(LINE.len()).any(|b|b==LINE.as_bytes()));
          assert!(body.windows(14).any(|b|b==b"gpt-transcribe"));
          asr.lock().unwrap().push("asr".to_owned());
          let index = asr.lock().unwrap().len()-1;
          let ready = ready.clone();
          let asr_control = asr_control.clone();
          let race = asr_race.clone();
          let text = if matches!(mode, Mode::Smart(_) | Mode::SmartOverlap) {
              json!(smart_line(index))
          }else if matches!(mode, Mode::SmartRetry | Mode::SmartFailure) {
              if index == 0 { json!("妹妹打开了书。") } else { json!(smart_line(index-1)) }
          }else if matches!(mode,Mode::Multiple|Mode::LimitReached) {
              asr_inputs.lock().unwrap().last().unwrap()["input"].clone()
          }else if mode==Mode::WeakEvidence {
              json!("银行门口，妹妹打开了手里的信。")
          }else if mode==Mode::MissingWords || mode==Mode::FixedWords && asr_inputs.lock().unwrap().len()==1 {
              json!("银行门口，妹妹打开了书。")
          }else if let Mode::PriceRetake(heard)=mode {
              json!(if asr_inputs.lock().unwrap().len()==1 {PRICE_LINE}else{heard})
          }else if matches!(mode,Mode::VerifyReading(_)){
              json!("同事叫队完原稿，把信交给我。")
          }else if mode==Mode::Traditional{json!(TRADITIONAL_LINE)}
          else if particle{json!(PARTICLE_LINE)}else if mode==Mode::TwoReadings{json!(PAIR_LINE)}else{json!(LINE)};
          let recognition = recognition.clone();
          let overlap = overlap.clone();
          let first = asr.lock().unwrap().len()==1;
          async move{
            paced_peer(mode, 2000).await;
            if let Some(race) = race {
                race.started.wait().await;
                race.return_checks.wait().await;
            }
            if first {
                let interrupt = match mode {
                    Mode::SmartLease => Some("UPDATE tts_jobs SET lease_owner='other',lease_expires_at_ms=0 WHERE status='running'"),
                    Mode::SmartCancel => Some("UPDATE tts_jobs SET control='cancel' WHERE status='running'"),
                    Mode::SmartRevoke => Some("UPDATE tts_providers SET version=version+1 WHERE kind='voicestudio'"),
                    _ => None,
                };
                if let Some(sql) = interrupt {sqlx::query(sql).execute(&asr_control).await.unwrap();}
            }
            if matches!(mode,Mode::DetectorFailure | Mode::SmartFailure) && first {return Json(json!({"invalid":true}));}
            if matches!(mode, Mode::ParallelChecks | Mode::SmartOverlap) {
                if first { tokio::time::timeout(std::time::Duration::from_secs(5),overlap.wait()).await.unwrap(); }
                tokio::time::timeout(std::time::Duration::from_secs(5),recognition.wait()).await.unwrap();
            }
            if mode == Mode::SmartOverlap && first {
                // The next original must finish probing before this ASR can settle.
                tokio::time::timeout(std::time::Duration::from_secs(5),ready.notified()).await.unwrap();
            }
            Json(json!({"text":text}))
          }
      }))
      .route("/v1/responses",post(move|Json(v):Json<Value>|{
          let pool=pool.clone();
          assert_eq!(v["store"],false);assert!(v.get("tools").is_none());
          assert_eq!(v["model"],"gpt-6.3-astra");
          assert_eq!(v["reasoning"],json!({"effort":"low"}));
          let parts=v["input"][0]["content"].as_array().unwrap();
          let source:Value=serde_json::from_str(parts[0]["text"].as_str().unwrap()).unwrap();
          if matches!(mode,Mode::VerifyReading(_)) && parts.len()==2 && source.get("target").is_some(){
             assert_eq!(source["target"],"校");
             assert_eq!(source["focus"],"同事校对完");
             assert!(!parts[0]["text"].as_str().unwrap().contains("叫队"));
             assert!(!parts[0]["text"].as_str().unwrap().contains("jiao4"));
          }else if particle && parts.len()==5 {
             assert_eq!(source["focus"], "轻轻地");
             assert_eq!(source["passage"], PARTICLE_LINE);
             assert!(!parts[0]["text"].as_str().unwrap().contains("de5"));
          } else {
             assert!(source.get("focus").is_none());
          }
          if mode==Mode::Traditional{
             assert_eq!(source["passage"],TRADITIONAL_LINE);
          }
          assert_eq!(v["text"]["format"]["strict"],true);
          let audio:Vec<_>=parts.iter().filter(|part|part["type"]=="input_audio")
             .map(|part|STANDARD.decode(part["audio_url"].as_str().unwrap().split_once(',').unwrap().1).unwrap()).collect();
          let pos=counter.fetch_add(1,Ordering::SeqCst);
          let good=audio[0]!=original;
          let verdict=if parts.len()==2{
             judge.lock().unwrap().push("listen".to_owned());
             if let Mode::VerifyReading(answer)=mode {
                 assert_eq!(source.get("target").is_some(),pos==0);
                 json!({"fault":"clean","confidence":"high","phrase":"同事校对完","character":"校","pinyin":answer})
             } else if matches!(mode,Mode::Phrasing|Mode::PhrasingTie) {
                 json!({"fault":if good && mode==Mode::Phrasing{"clean"}else{"phrasing"},"confidence":"high","phrase":"","character":"","pinyin":""})
             } else if matches!(mode,Mode::PriceRetake(_)) {
                 json!({"fault":if good{"clean"}else{"prosody"},"confidence":"high","phrase":"","character":"","pinyin":""})
             } else if particle && (pos==0 || (pos==1 && mode!=Mode::ParticleOnce)) {
                 json!({"fault":"pronunciation","confidence":"high","phrase":if pos==0{"轻轻地"}else{"地走过"},"character":"地","pinyin":"de5"})
             } else if mode==Mode::Traditional && pos==0 {
                 json!({"fault":"pronunciation","confidence":"high","phrase":"銀行","character":"行","pinyin":"hang2"})
             } else if mode==Mode::TwoReadings && pos==1 {
                 json!({"fault":"pronunciation","confidence":"high","phrase":"重新","character":"重","pinyin":"chong2"})
             } else if (!good && matches!(mode,Mode::Pronounce|Mode::Unsure|Mode::RetakeLimit|Mode::TwoReadings)) || (mode==Mode::Persistent && pos<=1) {
                 json!({"fault":"pronunciation","confidence":if mode==Mode::Unsure{"medium"}else{"high"},"phrase":if pos==0{"银行"}else{"银行门口"},"character":"行","pinyin":"hang2"})
             } else {
                 json!({"fault":if good||matches!(mode,Mode::Clean|Mode::Multiple){"clean"}else{"pronunciation"},"confidence":"high","phrase":"门口","character":"门","pinyin":"men2"})
             }
          }else{
             assert_eq!(parts.len(),5);
             assert_eq!(parts[1]["text"],"录音 A");
             assert_eq!(parts[3]["text"],"录音 B");
             if !particle && !matches!(mode,Mode::Split|Mode::Persistent|Mode::RetakeLimit|Mode::TwoReadings|Mode::LastTakeWins){assert!(audio[0]==next||audio[1]==next)}
             assert_ne!(good,audio[1]!=original);
             judge.lock().unwrap().push(if good{"ba"}else{"ab"}.to_owned());
             let inconsistent=mode==Mode::Disagree || (mode==Mode::Split&&pos<=3) || (mode==Mode::LastTakeWins&&pos<2);
             if mode==Mode::TwoReadings && pos<=3 {
                 json!({"winner":"neither","a_ok":false,"b_ok":false,"confidence":"high"})
             }else if matches!(mode,Mode::ParticleTie|Mode::PhrasingTie){
                 json!({"winner":"tie","a_ok":true,"b_ok":true,"confidence":"high"})
             }else{
                 json!({"winner":if good||inconsistent{"A"}else{"B"},"a_ok":good,"b_ok":!good,"confidence":"high"})
             }
          };
          async move{
             if (pos==0 && mode!=Mode::PauseVote) || (pos==2 && mode==Mode::PauseVote){
                 let sql=match mode{
                     Mode::Pause|Mode::PauseVote=>"UPDATE tts_jobs SET control='pause' WHERE status='running'",
                     Mode::Revoke=>"UPDATE reading_models SET enabled=0,shared=0,version=version+1",
                     Mode::Cancel=>"UPDATE tts_jobs SET control='cancel' WHERE status='running'",
                     Mode::Lease=>"UPDATE tts_jobs SET lease_owner='other',lease_expires_at_ms=0 WHERE status='running'",
                     _=>"SELECT 1"
                 };
                 sqlx::query(sql).execute(&pool).await.unwrap();
             }
             if mode==Mode::Malformed{return Json(json!({"status":"incomplete","error":{"message":"secret"}}))}
             Json(json!({"status":"completed","output":[{"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":verdict.to_string()}]}]}))
          }
      }));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            race,
            measured,
            peak,
            header,
            f,
            h,
            url,
            profile,
            section,
            input,
            tts,
            calls,
            server,
        }
    }
    async fn submit(&self) -> String {
        let path = format!("/sections/{}/generate", self.section);
        let (status, v) = self
            .h
            .planner_post(&path, &self.input, "auto-one", self.header)
            .await;
        assert_eq!(status, 201, "{v}");
        let again = self
            .h
            .planner_post(&path, &self.input, "auto-one", self.header)
            .await;
        assert_eq!(again.1, v);
        v["id"].as_str().unwrap().to_owned()
    }
    async fn run(&self, id: &str, expected: &str) {
        SERVER.scope(self.url, self.f.run(id)).await;
        let info: (String, Option<String>, Option<String>) =
            sqlx::query_as("SELECT status,error_code,error_message FROM tts_jobs WHERE id=?")
                .bind(id)
                .fetch_one(&self.f.w.pool)
                .await
                .unwrap();
        assert_eq!(
            info.0,
            expected,
            "{info:?} {:?}",
            self.calls.lock().unwrap()
        );
    }
    async fn stats(&self, id: &str) -> (i64, i64, i64, i64) {
        sqlx::query_as(
            "SELECT checked,replaced,extra_tts,readings FROM tts_auto_jobs WHERE job_id=?",
        )
        .bind(id)
        .fetch_one(&self.f.w.pool)
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn a_unanimous_retake_cannot_drop_the_percent_sign() {
    for (heard, state, published) in [
        ("她走到门口，发现票价又涨了百分之十五。", "completed", 1),
        ("她走到门口，发现票价又涨了十五。", "paused", 0),
    ] {
        let a = Trial::engine(Mode::PriceRetake(heard), 1, "qwen3-tts").await;
        let id = a.submit().await;
        a.run(&id, state).await;
        assert_eq!(a.stats(&id).await, (published, published, 1, 0));
        let calls = a.calls.lock().unwrap().clone();
        for key in ["ab", "ba"] {
            assert_eq!(calls.iter().filter(|s| *s == key).count(), 1);
        }
        let packets = a.tts.lock().unwrap().clone();
        assert_eq!(packets.len(), 2);
        assert!(packets.iter().all(|p| p["input"] == PRICE_LINE));
        let actual: i64 =
            sqlx::query_scalar("SELECT count(*) FROM audio_renditions WHERE section_id=?")
                .bind(&a.section)
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
        assert_eq!(actual, published);
    }
}

#[tokio::test]
async fn auto_narration_blind_winner_and_clean_early_exit() {
    for mode in [Mode::Clean, Mode::Repair] {
        let mut a = Trial::setup(mode, 3).await;
        let id = a.submit().await;
        a.run(&id, "completed").await;
        let (saved, original, effective, identity): (String, String, String, Option<String>) =
            sqlx::query_as(
                "SELECT a.planner_json,j.planner_json,n.effective_plan,a.synthesis_identity
            FROM tts_jobs j JOIN tts_auto_jobs n ON j.id=n.job_id
            JOIN audio_renditions a ON a.id=j.result_rendition_id WHERE j.id=?",
            )
            .bind(&id)
            .fetch_one(&a.f.w.pool)
            .await
            .unwrap();
        assert_eq!(saved, effective);
        assert!(saved.contains("hang2") && !original.contains("hang2"));
        let snapshot = tts::queue::local::snapshot(&mut a.f.w.pool.acquire().await.unwrap(), &id)
            .await
            .unwrap();
        assert_eq!(identity, Some(snapshot.to_string()));
        let audio =
            a.h.call(
                "GET",
                &format!("/sections/{}/audio", a.section),
                None,
                Value::Null,
            )
            .await;
        assert_eq!(audio.0, 200);
        assert_eq!(audio.1["items"][0]["narration_job_id"], id);
        assert!(!audio.1.to_string().contains("hang2"));
        let repairs = i64::from(mode == Mode::Repair);
        assert_eq!(a.stats(&id).await, (1, repairs, repairs, 1));
        let list = a.calls.lock().unwrap().clone();
        assert_eq!(&list[..3], ["text", "asr", "listen"]);
        let tts = a.tts.lock().unwrap().clone();
        assert!(tts[0]["input"].as_str().unwrap().contains("[h]"));
        assert_eq!(tts[0]["seed"], 123);
        if mode == Mode::Repair {
            assert_eq!(list.len(), 7);
            assert!(list[5..].contains(&"ab".to_string()) && list[5..].contains(&"ba".to_string()));
            assert_ne!(tts[1]["seed"], 123);
            assert!(tts[1]["input"].as_str().unwrap().contains("[m]"));
        } else {
            assert_eq!(list.len(), 3)
        }
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM audio_renditions WHERE section_id=?")
                .bind(&a.section)
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
        assert_eq!(count, 1);
        let path: String =
            sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE section_id=?")
                .bind(&a.section)
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
        let bytes = std::fs::read(a.f.w.files.resolve(&path).unwrap()).unwrap();
        let samples = decode_pcm_24k_mono(&bytes).await;
        assert_eq!(
            detected_chunk_index(&samples, &[410., 570.]),
            repairs as usize
        );
        let published_again: i64 =
            sqlx::query_scalar("SELECT count(*) FROM tts_auto_calls WHERE file_path IS NOT NULL")
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
        assert_eq!(published_again, 0);
    }
}

#[tokio::test]
async fn auto_narration_pause_settles_once_and_uncertain_call_never_replays() {
    for mode in [Mode::Pause, Mode::PauseVote, Mode::Lease] {
        let a = Trial::setup(mode, 3).await;
        let id = a.submit().await;
        if mode == Mode::Pause || mode == Mode::PauseVote {
            a.run(&id, "paused").await;
            a.f.control(&id, "resume").await;
            a.run(&id, "completed").await;
            assert_eq!(a.calls.lock().unwrap().len(), 7);
            assert_eq!(a.stats(&id).await, (1, 1, 1, 1));
        } else {
            a.run(&id, "running").await;
            a.f.w.recover().await.unwrap();
            a.run(&id, "failed").await;
            let code: String = sqlx::query_scalar("SELECT error_code FROM tts_jobs WHERE id=?")
                .bind(&id)
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
            assert_eq!(code, "AUTO_UNCERTAIN");
            assert_eq!(a.calls.lock().unwrap().len(), 3);
        }
    }
}

#[tokio::test]
async fn auto_narration_release_and_failure_guards() {
    for mode in [Mode::Cancel, Mode::Revoke, Mode::Malformed] {
        let a = Trial::setup(mode, 1).await;
        let id = a.submit().await;
        a.run(
            &id,
            if mode == Mode::Cancel {
                "canceled"
            } else {
                "failed"
            },
        )
        .await;
        assert_eq!(a.calls.lock().unwrap().len(), 3);
        assert_eq!(a.tts.lock().unwrap().len(), 1);
        if mode != Mode::Cancel {
            let code: String = sqlx::query_scalar("SELECT error_code FROM tts_jobs WHERE id=?")
                .bind(&id)
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
            assert_eq!(
                code,
                if mode == Mode::Revoke {
                    "AUTO_REVOKED"
                } else {
                    "AUTO_OFFLINE"
                }
            );
        }
        let mut tx = a.f.w.pool.begin().await.unwrap();
        assert!(apply_control(&mut tx, &a.f.user, &id, "retry")
            .await
            .is_err());
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audio_renditions WHERE section_id=?")
            .bind(&a.section)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(n, 0);
    }
}

#[tokio::test]
async fn auto_narration_no_consensus_never_publishes_and_split_is_charged_per_send() {
    for mode in [Mode::Disagree, Mode::Split] {
        let split = mode == Mode::Split;
        let limit = if split { 3 } else { 1 };
        let a = Trial::setup(mode, limit).await;
        let id = a.submit().await;
        a.run(&id, if split { "completed" } else { "paused" }).await;
        let count = i64::from(split);
        assert_eq!(a.stats(&id).await, (count, count, limit, 1));
        assert_eq!(a.tts.lock().unwrap().len() as i64, limit + 1);
        let mut tx = a.f.w.pool.begin().await.unwrap();
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audio_renditions WHERE section_id=?")
            .bind(&a.section)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(n, count);
        if !split {
            assert!(apply_control(&mut tx, &a.f.user, &id, "resume")
                .await
                .is_err())
        }
    }
}

#[tokio::test]
async fn auto_narration_permission_snapshot_and_batch_consent() {
    let a = Trial::setup(Mode::Clean, 0).await;
    let path = format!("/sections/{}/generate", a.section);
    assert_eq!(
        a.h.planner_post(&path, &a.input, "profile-off", HEADER)
            .await
            .0,
        412
    );
    sqlx::query("UPDATE reading_models SET repair_limit=3 WHERE id=?")
        .bind(&a.profile)
        .execute(&a.f.w.pool)
        .await
        .unwrap();
    for (field, value) in [
        ("profile_version", json!(2)),
        ("scope_token", json!("stale")),
        ("consent", json!(false)),
    ] {
        let mut v = a.input.clone();
        v["cosy_auto"][field] = value;
        assert_eq!(
            a.h.planner_post(&path, &v, "invalid-approval", HEADER)
                .await
                .0,
            412
        )
    }
    assert_eq!(
        a.h.planner_post(&path, &a.input, "wrong-planner", &[])
            .await
            .0,
        422
    );
    let batch = format!("/books/{}/generate-batch", a.f.book);
    let mut body =
        json!({"scope":{"kind":"book"},"preset_id":a.input["preset_id"],"skip_existing":false});
    let (status, preview) =
        a.h.planner_post(&format!("{batch}/preview"), &body, "preview", HEADER)
            .await;
    assert_eq!(status, 200, "{preview}");
    assert_eq!(preview["automatic"]["items"][0]["id"], a.profile);
    body["cosy_auto"] = a.input["cosy_auto"].clone();
    assert_eq!(
        a.h.planner_post(&batch, &body, "batch-auto", HEADER)
            .await
            .0,
        412
    );
    body["cosy_auto"]["scope_token"] = preview["automatic"]["scope_token"].clone();
    let (status, created) = a.h.planner_post(&batch, &body, "batch-auto", HEADER).await;
    assert_eq!(status, 201, "{created}");
    let id: String = sqlx::query_scalar("SELECT job_id FROM tts_auto_jobs")
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
    a.run(&id, "completed").await;
}

#[tokio::test]
async fn export_contract_fixtures_auto_narration_report_and_release() {
    let mut a = Trial::setup(Mode::Disagree, 1).await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    let path = format!("/jobs/{id}/narration");
    let report = a.h.call("GET", &path, None, Value::Null).await;
    assert_eq!(report.0, StatusCode::OK);
    let review = &report.1["review"];
    assert_eq!(review["passage"], LINE);
    assert_eq!(report.1["summary"]["extra_tts"], 1);
    assert!(!report.1.to_string().contains("synthetic-auto-test"));
    let audio = format!("{path}/{}/preview", review["digest"].as_str().unwrap());
    assert_eq!(a.h.auto_preview(&audio).await.len(), 32);
    let body = json!({"part":review["part"],"digest":review["digest"],"accept_original":true});
    let mut stale = body.clone();
    stale["part"] = json!(2);
    assert_eq!(a.h.call("POST", &path, None, stale).await.0, 422);
    let accepted = a.h.call("POST", &path, None, body.clone()).await;
    assert_eq!(accepted.0, StatusCode::OK, "{:?}", accepted.1);
    assert_ne!(a.h.call("POST", &path, None, body.clone()).await.0, 200);
    let held = a.h.call("GET", &audio, None, Value::Null).await;
    assert_eq!(held.0, 404);
    let calls = a.calls.lock().unwrap().len();
    a.run(&id, "completed").await;
    assert_eq!(calls, a.calls.lock().unwrap().len());
    assert_eq!(a.tts.lock().unwrap().len(), 2);
    let done = a.h.call("GET", &path, None, Value::Null).await;
    assert_eq!(done.1["review"], Value::Null);
    assert_eq!(done.1["choices"][0]["manual"], true);
    let job =
        a.h.call("GET", &format!("/jobs/{id}"), None, Value::Null)
            .await;
    assert_eq!(job.1["automatic"]["phase"], "complete");
    assert!(!job.1.to_string().contains("银行"));
    let wires = json!([
        {"path":"/jobs/{id}/narration","method":"get","status":200,"response":report.1},
        {"path":"/jobs/{id}/narration","method":"get","status":200,"response":done.1},
        {"path":"/jobs/{id}/narration","method":"post","status":200,"request":body,"response":accepted.1},
        {"path":"/jobs/{id}/narration/{digest}/preview","method":"get","status":404,"response":held.1},
        {"path":"/jobs/{id}","method":"get","status":200,"response":job.1}
    ]);
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let dto = json!({
            "AutomaticNarration":a.input["cosy_auto"],
            "NarrationReport":report.1,
            "NarrationSummary":job.1["automatic"]
        });
        std::fs::write(
            std::path::Path::new(&path).with_file_name("auto-dto.json"),
            serde_json::to_vec(&dto).unwrap(),
        )
        .unwrap();
        std::fs::write(
            std::path::Path::new(&path)
                .parent()
                .unwrap()
                .join("auto-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn auto_narration_audits_every_packet_before_publishing_a_multi_packet_section() {
    let mut a = Trial::setup(Mode::Multiple, 1).await;
    let id = a.submit().await;
    a.run(&id, "completed").await;
    let parts = a.tts.lock().unwrap().len() as i64;
    assert!(parts >= 2);
    assert_eq!(a.stats(&id).await, (parts, 0, 0, 0));
    let (status, report) =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await;
    assert_eq!(status, 200);
    assert_eq!(report["summary"]["requests"], 1 + 2 * parts);
    assert_eq!(report["total"], parts);
    assert_eq!(report["choices"], json!([]));
    assert_eq!(a.calls.lock().unwrap().len() as i64, 1 + 2 * parts);
}

#[tokio::test]
async fn auto_narration_binds_a_held_decision_to_the_file_and_the_grant() {
    let mut a = Trial::setup(Mode::Disagree, 1).await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    let path = format!("/jobs/{id}/narration");
    let report = a.h.call("GET", &path, None, Value::Null).await.1;
    let digest = report["review"]["digest"].as_str().unwrap();
    let preview = format!("{path}/{digest}/preview");
    let file: String = sqlx::query_scalar("SELECT file_path FROM tts_job_chunks WHERE job_id=?")
        .bind(&id)
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
    let file = a.f.w.files.resolve(&file).unwrap();
    let original = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"changed").unwrap();
    let accept = json!({"part":1,"digest":digest,"accept_original":true});
    assert_eq!(a.h.call("GET", &preview, None, Value::Null).await.0, 404);
    assert_eq!(a.h.call("POST", &path, None, accept.clone()).await.0, 404);
    std::fs::write(&file, original).unwrap();
    sqlx::query("UPDATE reading_models SET version=version+1 WHERE id=?")
        .bind(&a.profile)
        .execute(&a.f.w.pool)
        .await
        .unwrap();
    assert!(a.h.call("GET", &path, None, Value::Null).await.1["review"].is_null());
    assert_eq!(a.h.call("GET", &preview, None, Value::Null).await.0, 404);
    assert_eq!(a.h.call("POST", &path, None, accept).await.0, 422);
    assert_eq!(a.f.status(&id).await, "paused");
    assert_eq!(a.stats(&id).await, (0, 0, 1, 1));
    a.f.control(&id, "cancel").await;
    assert_eq!(a.f.status(&id).await, "canceled");
}

#[tokio::test]
async fn auto_narration_respects_a_full_manual_dictionary_without_a_text_call() {
    let mut a = Trial::setup(Mode::Clean, 1).await;
    a.input["cosy_readings"] = json!((0..32)
        .map(|i| format!("{} a1", char::from_u32(0x4e00 + i).unwrap()))
        .collect::<Vec<_>>()
        .join("\n"));
    let id = a.submit().await;
    a.run(&id, "completed").await;
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["asr", "listen"]);
    assert_eq!(a.stats(&id).await, (1, 0, 0, 0));
    let result =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await;
    assert_eq!(result.1["summary"]["requests"], 2);
}
