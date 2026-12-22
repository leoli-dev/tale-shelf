//! 每个部署实例统一管理一套工作流。授权绑定到含接收方信息的具体版本。任务不携带网址或凭据。
use super::*;
use sqlx::SqliteConnection;

pub(in crate::tts) const SITE: &str = "site-workflow";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::tts) struct Route {
    pub service: String,
    pub model: String,
}
impl Route {
    pub async fn connection(&self, c: &mut SqliteConnection) -> Result<Connection, ApiError> {
        if !self.is_text() {
            return Err(invalid());
        }
        let mut conn = Connection::service(c, &self.service).await?;
        conn.view.model.clone_from(&self.model);
        Ok(conn)
    }
    fn is_text(&self) -> bool {
        matches!(self.service.as_str(), "openai" | "local" | "deepseek")
            && profile::model_for(&self.service, &self.model)
    }
}
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy, Debug)]
#[serde(rename_all = "snake_case")]
pub(in crate::tts) enum Mode {
    Disabled,
    Standard,
    Smart,
    Required,
}
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy, Debug)]
#[serde(rename_all = "snake_case")]
pub(in crate::tts) enum Listen {
    Off,
    Fallback,
    Suspect,
    Always,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub(in crate::tts) enum TonePolicy {
    #[default]
    Lenient,
    Strict,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy, Debug)]
#[serde(rename_all = "snake_case")]
pub(in crate::tts) enum Finish {
    Best,
    Local,
    Text,
    Quick,
}

impl Finish {
    pub fn name(self) -> &'static str {
        match self {
            Self::Best => "best",
            Self::Local => "local",
            Self::Text => "text",
            Self::Quick => "best",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::tts) struct Settings {
    pub mode: Mode,
    pub segment: Option<Route>,
    pub annotate: Option<Route>,
    pub transcribe: bool,
    pub tones: bool,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    pub tone_policy: Option<TonePolicy>,
    pub acoustic: bool,
    pub analyze: Option<Route>,
    pub retake: bool,
    pub limit: i64,
    pub listen: Listen,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct SttRoutes {
    alignment: Route,
    manual: Route,
    automatic: Route,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    settings: Settings,
    stt: SttRoutes,
    // Omitting this field preserves the existing installation-wide audio
    // quality grant when editing other steps.
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    allow_quality: Option<bool>,
}
pub(in crate::tts) struct Site {
    pub version: i64,
    pub(super) valid_from: i64,
    pub settings: Settings,
    stt: SttRoutes,
}

fn problem(message: &'static str) -> ApiError {
    fail(
        StatusCode::UNPROCESSABLE_ENTITY,
        "WORKFLOW_INVALID",
        message,
    )
}

impl Site {
    pub fn judge(&self) -> Option<&Route> {
        self.settings.analyze.as_ref().filter(|r| {
            self.settings.mode != Mode::Disabled
                && r.is_text()
                && !r.model.to_ascii_lowercase().contains("astra")
        })
    }

    // Only after the same access checks as describe(). No URL path or key.
    pub async fn judge_label(&self, c: &mut SqliteConnection) -> Result<Option<String>, ApiError> {
        let Some(route) = self.judge() else {
            return Ok(None);
        };
        let p = profile::list(c)
            .await?
            .into_iter()
            .find(|p| p.service == route.service && p.enabled)
            .ok_or_else(stale)?;
        let origin = reqwest::Url::parse(&p.base_url)
            .map_err(internal)?
            .origin()
            .ascii_serialization();
        Ok(Some(format!(
            "{} · {} · {}",
            route.service, route.model, origin
        )))
    }

    // Follow-up synthesis uses the same VoiceStudio provider and only the
    // explicitly configured local transcription route. Never fall back to
    // the site's cloud recognizer, text model or audio judge.
    pub fn finish_option(&self) -> Finish {
        if self.settings.retake && self.settings.transcribe && self.stt.automatic.service == "local"
        {
            Finish::Local
        } else {
            Finish::Best
        }
    }

    // This choice never drops an audio listener or substitutes an official
    // transcription service for the installation's local recognizer.
    fn supports_quick(&self) -> bool {
        self.settings.listen == Listen::Off
            && self.settings.acoustic
            && self.finish_option() == Finish::Local
    }

    pub async fn load(c: &mut SqliteConnection) -> Result<Self, ApiError> {
        let (version, valid_from, w, s): (i64, i64, String, String) = sqlx::query_as(
            "SELECT w.version,w.valid_from,w.settings,s.routes FROM speech_workflow w CROSS JOIN stt_settings s",
        )
        .fetch_one(c)
        .await
        .map_err(internal)?;
        Ok(Self {
            version,
            valid_from,
            settings: serde_json::from_str(&w).map_err(internal)?,
            stt: serde_json::from_str(&s).map_err(internal)?,
        })
    }

    // The generation form and enrollment must resolve the same recipients.
    // Only new jobs can drop an unavailable listener. Never relax a running
    // job's grant or hide another missing service.
    async fn preview(
        &mut self,
        c: &mut SqliteConnection,
        admin: bool,
    ) -> Result<Vec<String>, ApiError> {
        let steps = self.describe(c, admin).await;
        if steps.is_err() && self.settings.listen != Listen::Off && self.judge().is_some() {
            self.settings.listen = Listen::Off;
            return self.describe(c, admin).await;
        }
        steps
    }

    // Return the exact recipients and capabilities to be approved. Use origins
    // only, not local paths or the administrator's provider secrets.
    pub(super) async fn describe(
        &self,
        c: &mut SqliteConnection,
        admin: bool,
    ) -> Result<Vec<String>, ApiError> {
        let w = &self.settings;
        let mut steps = vec!["本地文本预处理".to_string()];
        if w.mode == Mode::Disabled {
            return Ok(vec![]);
        }
        let services = profile::list(c).await?;
        let recipient = |service: &str| -> Result<String, ApiError> {
            let p = services
                .iter()
                .find(|p| p.service == service && p.enabled && (admin || p.shared))
                .ok_or_else(|| problem("所选服务未启用或未授权给当前用户，请检查服务商设置"))?;
            Ok(reqwest::Url::parse(&p.base_url)
                .map_err(internal)?
                .origin()
                .ascii_serialization())
        };
        let describe = |route: &Route, role: &str| -> Result<String, ApiError> {
            Ok(format!(
                "{role} · {} · {}",
                route.model,
                recipient(&route.service)?
            ))
        };
        if let Some(route) = &w.segment {
            steps.push(describe(route, "正文分句")?)
        }
        if let Some(route) = &w.annotate {
            steps.push(describe(
                route,
                "多音字注音（CosyVoice3 或开启声调检测时）",
            )?)
        }
        steps.push("按所选语音来源合成".to_owned());
        if w.transcribe {
            let cfg = crate::stt::Config::routed(c, "automatic")
                .await
                .map_err(internal)?;
            if !cfg.view.enabled || !cfg.view.generation_quality || cfg.view.endpoint_url.is_empty()
            {
                return Err(problem(
                    "请先启用智能优化所选的识别服务，并允许生成音频质检",
                ));
            }
            steps.push(format!(
                "音频转写 · {} · {}",
                cfg.view
                    .model
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or_default(),
                crate::stt::endpoint(&cfg.view.endpoint_url)
                    .map_err(|_| invalid())?
                    .origin()
                    .ascii_serialization()
            ));
        }
        if w.tones {
            let mode = match w.tone_policy.unwrap_or_default() {
                TonePolicy::Lenient if w.acoustic && w.transcribe => {
                    "宽松，转写和声音正常时可跳过未对齐的拼音"
                }
                TonePolicy::Lenient => "未同时开启转写和声音检查，未对齐时仍需核对",
                TonePolicy::Strict => "严格，未对齐时需要核对",
            };
            steps.push(format!(
                "音频声调检测 · HanziFlow · {} · {mode}",
                recipient("hanziflow")?
            ))
        }
        if w.acoustic {
            steps.push("本地检测停顿、语速与异常声音".into())
        }
        if let Some(route) = &w.analyze {
            steps.push(describe(route, "正文及检测结果分析")?)
        }
        if w.retake {
            steps.push(format!("首次优化 · 每节最多额外合成 {} 次", w.limit))
        }
        if w.listen != Listen::Off {
            let when = match w.listen {
                Listen::Always => "每段",
                Listen::Suspect => "存疑时",
                _ => "最后兜底",
            };
            steps.push(format!(
                "{when}发送正文及音频 · {} · {}（非常昂贵）",
                listening::JUDGE,
                recipient("openai")?
            ));
        }
        Ok(steps)
    }
    async fn validate(&self, c: &mut SqliteConnection, old: &Self) -> Result<(), ApiError> {
        let w = &self.settings;
        let stt = &self.stt;
        for (i, target) in [&stt.alignment, &stt.manual, &stt.automatic]
            .into_iter()
            .enumerate()
        {
            match target.service.as_str() {
                "local"
                    if target.model.len() <= 4096
                        && !target.model.chars().any(char::is_control)
                        && target.model.trim() == target.model => {}
                "openai" if profile::valid_model(&target.model) => {
                    if i < 2 && target.model != "whisper-1" {
                        return Err(problem("逐词跟读和手动质检需要支持词级时间戳的模型"));
                    }
                    if self.stt != old.stt
                        && !Connection::service(c, "openai")
                            .await
                            .is_ok_and(|p| p.view.shared)
                    {
                        return Err(problem("使用官方 STT 前请启用并共享 OpenAI 连接"));
                    }
                }
                _ => return Err(problem("请检查语音识别来源和模型标识")),
            }
        }
        if !(1..=6).contains(&w.limit)
            || [&w.segment, &w.annotate, &w.analyze]
                .into_iter()
                .flatten()
                .any(|r| !r.is_text())
        {
            return Err(problem("请检查文字模型标识和额外合成上限"));
        }
        if w.mode == Mode::Disabled {
            return Ok(());
        }
        let detects = w.acoustic || w.transcribe || w.tones;
        if !detects
            && (w.analyze.is_some()
                || matches!(w.listen, Listen::Fallback | Listen::Suspect)
                || (w.retake && w.listen != Listen::Always))
        {
            return Err(problem("综合分析、疑点听审或自动重读需要先启用相应检测"));
        }
        // A mandatory policy must also work for ordinary users.
        self.describe(c, w.mode != Mode::Required).await?;
        Ok(())
    }
}

async fn admin_view(c: &mut SqliteConnection) -> Result<Json<Value>, ApiError> {
    let site = Site::load(c).await?;
    Ok(Json(
        json!({"version":site.version,"settings":site.settings,"stt":site.stt}),
    ))
}
pub(super) async fn read(
    State(s): State<LibraryState>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, false).await?;
    let mut tx = s.auth.pool.begin().await.map_err(internal)?;
    admin_view(&mut tx).await
}
pub(super) async fn write(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictJson(edit): StrictJson<Edit>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    require_admin_in(&mut tx, &h, RequestId, true).await?;
    let old = Site::load(&mut tx).await?;
    precondition(&h, old.version)?;
    let mut site = Site {
        version: old.version,
        valid_from: old.valid_from,
        settings: edit.settings,
        stt: edit.stt,
    };
    // Older clients may omit this option. Never lower an existing strict policy.
    site.settings.tone_policy = Some(
        site.settings
            .tone_policy
            .or(old.settings.tone_policy)
            .unwrap_or_default(),
    );
    if site.stt != old.stt || edit.allow_quality.is_some() {
        sqlx::query("UPDATE stt_settings SET routes=?,generation_quality=coalesce(?,generation_quality),version=version+1,updated_at_ms=?")
            .bind(serde_json::to_string(&site.stt).map_err(internal)?)
            .bind(edit.allow_quality)
            .bind(crate::auth::now_ms())
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    site.validate(&mut tx, &old).await?;
    // A job keeps its tone policy and its opt-out from cloud listening.
    // Reducing access or changing an existing listening grant still revokes it.
    let mut prior = old.settings;
    prior.tone_policy = site.settings.tone_policy;
    let previous_listen = prior.listen;
    if prior.listen == Listen::Off {
        prior.listen = site.settings.listen;
    }
    let revoke = prior != site.settings;
    sqlx::query("UPDATE speech_workflow SET settings=?,version=version+1,valid_from=CASE WHEN ? THEN version+1 ELSE valid_from END")
        .bind(serde_json::to_string(&site.settings).map_err(internal)?)
        .bind(revoke)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    // Changing only the listener revokes all outstanding listening grants.
    // A previously valid opt-out or completed plan can still be reviewed
    // locally. Never revive an older revocation or change a TTS grant.
    prior.listen = site.settings.listen;
    if revoke
        && previous_listen != site.settings.listen
        && prior == site.settings
        && site.stt == old.stt
        && edit.allow_quality.is_none()
    {
        sqlx::query(
            "UPDATE tts_auto_jobs SET listen_allowed=0,profile_version=(SELECT version FROM speech_workflow)
             WHERE profile_id=? AND profile_version BETWEEN ? AND ? AND
             (listen_allowed=0 OR EXISTS(SELECT 1 FROM tts_jobs j WHERE j.id=tts_auto_jobs.job_id
               AND j.status IN ('paused','queued','running') AND j.chunks_total>0
               AND j.chunks_done=j.chunks_total AND checked=j.chunks_total))",
        )
        .bind(SITE).bind(old.valid_from).bind(old.version).execute(&mut *tx).await.map_err(internal)?;
    }
    let out = admin_view(&mut tx).await?;
    tx.commit().await.map_err(internal)?;
    Ok(out)
}

pub(super) async fn policy(
    State(s): State<LibraryState>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, user) = library::begin(&s, &h, false).await?;
    let admin: bool = sqlx::query_scalar("SELECT role='admin' FROM users WHERE id=? AND active")
        .bind(user)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let mut site = Site::load(&mut tx).await?;
    let steps = site.preview(&mut tx, admin).await;
    let quick_steps =
        if steps.is_ok() && site.settings.mode != Mode::Disabled && site.supports_quick() {
            let judge = site.settings.analyze.take();
            let quick = site.describe(&mut tx, admin).await.ok();
            site.settings.analyze = judge;
            quick
        } else {
            None
        };
    let w = &site.settings;
    let active = w.mode != Mode::Disabled;
    let judge = if steps.is_ok() {
        site.judge_label(&mut tx).await?
    } else {
        None
    };
    Ok(Json(
        json!({"version":site.version,"mode":w.mode,"ready":steps.is_ok()&&w.mode!=Mode::Disabled,"steps":steps.unwrap_or_default(),
        "limit":if active && w.retake{w.limit}else{0},"listen":if active{w.listen}else{Listen::Off},"quick_steps":quick_steps,
        "text_judge":judge,"finish": (active && (w.listen!=Listen::Off||judge.is_some()||site.finish_option()==Finish::Local)).then(||site.finish_option()),
        "sends_data":active && (w.segment.is_some()||w.annotate.is_some()||w.transcribe||w.tones||w.analyze.is_some()||w.listen!=Listen::Off)}),
    ))
}

pub(super) async fn enroll(
    c: &mut SqliteConnection,
    id: &str,
    version: i64,
    finish: Option<Finish>,
) -> Result<(), ApiError> {
    let mut site = Site::load(c).await?;
    if site.version != version || site.settings.mode == Mode::Disabled {
        return Err(stale());
    }
    let admin:bool=sqlx::query_scalar("SELECT role='admin' FROM users u JOIN tts_jobs j ON j.owner_id=u.id WHERE j.id=? AND u.active").bind(id).fetch_one(&mut *c).await.map_err(internal)?;
    if finish == Some(Finish::Text) {
        site.settings.listen = Listen::Off;
    }
    site.preview(c, admin).await?;
    if finish == Some(Finish::Quick) && !site.supports_quick()
        || finish == Some(Finish::Text) && site.judge().is_none()
        || finish == Some(Finish::Local) && site.finish_option() != Finish::Local
        || finish.is_some()
            && site.settings.listen == Listen::Off
            && site.judge().is_none()
            && site.finish_option() != Finish::Local
    {
        return Err(stale());
    }
    let n=sqlx::query("INSERT INTO tts_auto_jobs(job_id,profile_id,profile_version,provider_version,repair_limit,retake_enabled,tone_policy,listen_allowed,finish_mode,quick)
        SELECT j.id,?,?,p.version,?,?,?,?,?,? FROM tts_jobs j JOIN tts_providers p ON p.id=j.provider_id AND p.enabled AND p.kind='voicestudio'
        WHERE j.id=? AND j.kind='section' AND j.model_key=(j.planner_json->>'model')
        AND (j.planner_json->>'version') IN (?,?) AND NOT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=j.id)")
        .bind(SITE).bind(version).bind(site.settings.limit).bind(site.settings.retake)
        .bind(match site.settings.tone_policy.unwrap_or_default() {TonePolicy::Lenient=>"lenient", TonePolicy::Strict=>"strict"})
        .bind(site.settings.listen!=Listen::Off)
        .bind(finish.map(Finish::name))
        .bind(finish == Some(Finish::Quick))
        .bind(id).bind(crate::tts::planner::COSY_NARRATION).bind(crate::tts::planner::NARRATION)
        .execute(c).await.map_err(internal)?.rows_affected();
    if n != 1 {
        return Err(stale());
    }
    Ok(())
}

pub(in crate::tts) async fn check_required(
    c: &mut SqliteConnection,
    id: &str,
) -> Result<(), ApiError> {
    let required:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_jobs j JOIN tts_providers p ON p.id=j.provider_id
        CROSS JOIN speech_workflow w WHERE j.id=? AND j.kind='section' AND p.kind='voicestudio' AND j.model_key!='kittentts'
        AND j.options_json->>'language'='zh' AND w.settings->>'mode'='required')")
        .bind(id).fetch_one(c).await.map_err(internal)?;
    if required {
        return Err(problem(
            "管理员要求启用智能优化，请重新打开生成窗口并确认本次设置",
        ));
    }
    Ok(())
}
