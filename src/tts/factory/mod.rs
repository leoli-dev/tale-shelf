//! 语音工厂 0.6 整节协议。调度、注册和清理由外层负责。POST 前持久化 UUID 和私有输入，
//! 轮询或接收前保存首次确认的请求摘要。只有发布方在核对持久化或取消状态后才能决定何时删除。

// Serde's derived struct visitor also accepts positional arrays. Keep its
// field and duplicate-key checks, but only enter it through a JSON map.
// With remote = "Self" the derive supplies an inherent deserialize method.
macro_rules! json_object {
    ($ty:ident) => {
        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct Object;
                impl<'de> serde::de::Visitor<'de> for Object {
                    type Value = $ty;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str(concat!("a ", stringify!($ty), " object"))
                    }
                    fn visit_map<A: serde::de::MapAccess<'de>>(
                        self,
                        map: A,
                    ) -> Result<$ty, A::Error> {
                        $ty::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    }
                }
                d.deserialize_map(Object)
            }
        }
    };
    ($ty:ident, serialize) => {
        json_object!($ty);
        impl serde::Serialize for $ty {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                $ty::serialize(self, s)
            }
        }
    };
}

mod fingerprint;
pub mod input;
pub mod provider;
pub(crate) mod reports;
mod response;
pub(crate) mod symbols;
pub mod task;
#[cfg(test)]
pub(crate) mod testdata;
#[cfg(test)]
mod tests;

use input::{Model, Section};
use task::{Expected, State, Summary, Task};

use crate::http::{ApiError, RequestId};
use axum::http::StatusCode;
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::{header::*, Client as Http, RequestBuilder, Response, Url};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    time::{Duration, SystemTime},
};
use tempfile::TempPath;
use tokio::{fs::File, io::AsyncWriteExt};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Configuration,
    InvalidInput,
    Connect,
    Timeout,
    Transport,
    Protocol,
    Integrity,
    TooLarge,
    Storage,
    InsufficientSpace,
    Http {
        status: u16,
        retry_after: Duration,
        problem: Option<Problem>,
    },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

/// 当正文、读音、停顿、配置或参考逐字稿被拒绝时，为所属用户生成诊断。提示文字均由服务端预置，
/// 只从请求中读取标识和码点坐标。
pub(crate) fn diagnostic_error(
    diagnostic: &input::Diagnostic,
    section_id: Option<&str>,
    revision_id: Option<&str>,
) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "FACTORY_SECTION_INVALID",
        diagnostic_message(diagnostic),
        RequestId,
    )
    .with_diagnostic(diagnostic.json(section_id, revision_id))
}

pub(crate) fn diagnostic_message(diagnostic: &input::Diagnostic) -> &'static str {
    match diagnostic.kind {
        "text_empty" => "正文为空或只有空白，请填写正文后再生成。",
        "text_no_speech" => "本节正文没有可朗读的字母、数字或汉字，请补充正文或为符号设置读音后重试。",
        "text_too_large" => "正文超过 16 MiB 上传上限，请拆分章节后重试。",
        "text_control_character" => "正文包含不可见的控制字符，请删除该位置字符后重试。",
        "text_reserved_marker" => {
            "正文包含不支持的保留符号（如方括号或 <| 标记），请删除该符号后重试。"
        }
        "reading_out_of_range" => {
            "读音范围超出正文或起点不早于终点，请按原文位置重新选择并设置读音。"
        }
        "reading_overlap" => "读音范围重叠或顺序错误，请按原文位置递增设置且不要重叠。",
        "reading_multiline" => "读音范围不能跨行，请分开为每行设置读音。",
        "reading_blank" => "读音范围不能只有空白，请重新选择要设置读音的文字。",
        "reading_spoken_empty" => "读音的“希望读作”不能为空，请填写希望听到的读法。",
        "reading_spoken_no_speech" => {
            "读音的“希望读作”需要包含可朗读的字母、数字或汉字，请填写希望听到的读法。"
        }
        "reading_spoken_control" => "读音的“希望读作”包含控制字符，请删除后重试。",
        "reading_spoken_reserved" => "读音的“希望读作”包含不支持的保留符号，请删除后重试。",
        "reading_spoken_forbidden" => {
            "读音的“希望读作”不能包含方括号或换行，请删除后重试。"
        }
        "reading_phonetic_empty" => "读音的注音提示不能为空，请填写注音或留空。",
        "reading_phonetic_control" => "读音的注音提示包含控制字符，请删除后重试或留空。",
        "reading_phonetic_reserved" => {
            "读音的注音提示包含不支持的保留符号，请检查方括号和标记后重试。"
        }
        "reading_too_long" => {
            "连续字母、数字或单条读音超过模型单次上限，请在原文中用空格或标点分隔，或把读音改短后重试。"
        }
        "reading_phonetic_format" => {
            "注音提示只能替换“希望读作”中的汉字，其余字符需与“希望读作”一致；请检查方括号拼音，或留空使用原字。"
        }
        "break_out_of_range" => "停顿位置超出正文范围，请把停顿放在正文文字之间。",
        "break_pause_invalid" => "停顿需要是 0–3000 毫秒的整数。",
        "break_duplicate" => "同一个位置只能设置一次停顿，请移除重复停顿。",
        "break_inside_reading" => "停顿不能落在读音范围中间，请把停顿移到读音范围之外。",
        "break_inside_ordinal" => "停顿不能落在自动章节序号中间，请把停顿移到序号之外。",
        "break_inside_word" => "停顿不能落在连续的字母或数字中间，请把停顿移到该词或数字串之外。",
        "config_revision_invalid" => "正文版本标识无效，请刷新正文后重试。",
        "config_speed_invalid" => "语速需要是 0.8–1.3 之间的数字，请调整模型参数后重试。",
        "config_limit_invalid" => {
            "未通过质检字数上限需要是 0–100 之间的数字，请调整模型参数后重试。"
        }
        "reference_empty" => "参考声音的逐字稿为空，请修改参考声音的逐字稿后重试。",
        "reference_too_long" => "参考声音的逐字稿超过 2000 字，请缩短后重试。",
        "reference_control_character" => {
            "参考声音的逐字稿包含不可见的控制字符，请删除该位置字符后重试。"
        }
        "reference_reserved_marker" => {
            "参考声音的逐字稿包含不支持的保留符号，请删除该符号后重试。"
        }
        _ => "本节内容不符合整节生成要求，请按提示修改后重试。",
    }
}

/// 分开处理前置检查失败和协议失败，使发布方可以分类远端错误并向上传递本地数据库错误。
pub enum ReceiveFailure<E> {
    Factory(Error),
    Guard(E),
}

/// 区分 HTTP 状态码相同但恢复方式不同的响应。不得直接转发服务端任意字符串。
#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    NotFound,
    Gone,
    InvalidUpload,
    InvalidSection,
    Unauthorized,
    QueueFull,
    IdConflict,
    RetryUnavailable,
    ModelNotInstalled,
    ResourceDamaged,
}

async fn problem(response: Response) -> Option<Problem> {
    #[derive(serde::Deserialize)]
    #[serde(remote = "Self", deny_unknown_fields)]
    struct Body {
        code: String,
    }
    json_object!(Body);

    let status = response.status().as_u16();
    if !matches!(
        status,
        400 | 401 | 404 | 409 | 410 | 411 | 413 | 422 | 429 | 503
    ) {
        return None;
    }
    let bytes = tokio::time::timeout(Duration::from_secs(2), json_body(response, 2048))
        .await
        .ok()?
        .ok()?;
    let body: Body = serde_json::from_slice(&bytes).ok()?;
    match (status, body.code.as_str()) {
        (404, "not_found") => Some(Problem::NotFound),
        (410, "gone") => Some(Problem::Gone),
        (401, "unauthorized") => Some(Problem::Unauthorized),
        (429, "queue_full") => Some(Problem::QueueFull),
        (400, "length_mismatch")
        | (411, "content_length_required")
        | (
            413,
            "body_too_large"
            | "config_too_large"
            | "text_too_large"
            | "reference_too_large"
            | "spec_too_large"
            | "part_headers_too_large",
        )
        | (422, "invalid_id" | "invalid_parts" | "invalid_utf8" | "invalid_request") => {
            Some(Problem::InvalidUpload)
        }
        (422, "invalid_section_or_reference") => Some(Problem::InvalidSection),
        (409, "id_conflict") => Some(Problem::IdConflict),
        (409, "retry_unavailable") => Some(Problem::RetryUnavailable),
        (503, "model_not_installed") => Some(Problem::ModelNotInstalled),
        (503, "resource_damaged") => Some(Problem::ResourceDamaged),
        _ => None,
    }
}

fn network(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        Error::Timeout
    } else {
        Error::Transport
    }
}

fn uuid4(s: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(s).ok()?;
    (id.get_version_num() == 4 && id.get_variant() == uuid::Variant::RFC4122 && id.to_string() == s)
        .then_some(id)
}

fn delay(headers: &HeaderMap) -> Duration {
    let value = headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok());
    value
        .and_then(|s| {
            s.parse().ok().map(Duration::from_secs).or_else(|| {
                httpdate::parse_http_date(s)
                    .ok()?
                    .duration_since(SystemTime::now())
                    .ok()
            })
        })
        .unwrap_or(Duration::from_secs(3))
        .min(Duration::from_secs(86400))
}

fn single(headers: &HeaderMap, key: HeaderName) -> Result<Option<&str>, Error> {
    let mut values = headers.get_all(key).iter();
    let value = values
        .next()
        .map(|v| v.to_str())
        .transpose()
        .map_err(|_| Error::Protocol)?;
    if values.next().is_some() {
        return Err(Error::Protocol);
    }
    Ok(value)
}

async fn send(request: RequestBuilder) -> Result<Response, Error> {
    let response = request
        .header(ACCEPT_ENCODING, "identity")
        .send()
        .await
        // No redirects or automatic retries. Only a connector failure here
        // proves the request was never sent. Body reads still use network().
        .map_err(|e| {
            if e.is_connect() {
                Error::Connect
            } else {
                network(e)
            }
        })?;
    let h = response.headers();
    if h.contains_key("x-tsf-replay")
        || h.contains_key(CONTENT_RANGE)
        || single(h, CONTENT_ENCODING)?.is_some_and(|v| !v.eq_ignore_ascii_case("identity"))
        || single(h, HeaderName::from_static("x-taleshelf-speech-factory"))?
            .is_some_and(|v| v != "0.6")
    {
        return Err(Error::Protocol);
    }
    if !response.status().is_success() {
        return Err(Error::Http {
            status: response.status().as_u16(),
            retry_after: delay(h),
            problem: problem(response).await,
        });
    }
    Ok(response)
}

fn check_type(h: &HeaderMap, mime: &str) -> Result<(), Error> {
    if !single(h, CONTENT_TYPE)?.is_some_and(|v| {
        v.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case(mime)
    }) {
        return Err(Error::Protocol);
    }
    Ok(())
}

async fn json_body(mut response: Response, limit: usize) -> Result<Vec<u8>, Error> {
    check_type(response.headers(), "application/json")?;
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(Error::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if chunk.len() > limit - bytes.len() {
            return Err(Error::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub struct Client {
    http: Http,
    base: String,
    #[cfg(test)]
    pub(crate) verify_gate: Option<std::sync::Arc<crate::tts::worker::TestGate>>,
    #[cfg(test)]
    pub(crate) stage_gate: Option<std::sync::Arc<crate::tts::worker::TestGate>>,
    #[cfg(test)]
    pub(crate) available_override: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
}

pub(crate) enum DeleteCheck {
    Conflict,
    NeedsFence,
    Terminal,
}

fn extra_roots(pem: &[u8]) -> Result<Vec<reqwest::Certificate>, Error> {
    // Accept one or two complete CERTIFICATE blocks separated only by blank
    // lines. Bundle readers can skip arbitrary text between or after PEM
    // blocks, so parse the whole file strictly. Decode every block body and
    // let rustls validate each DER when the client builds its private trust
    // store. A malformed second block must fail the whole configuration
    // instead of silently leaving a partial trust set.
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let mut lines = std::str::from_utf8(pem)
        .map_err(|_| Error::Configuration)?
        .lines()
        .peekable();
    let mut roots: Vec<Vec<u8>> = Vec::new();
    while let Some(line) = lines.next() {
        if line != BEGIN {
            return Err(Error::Configuration);
        }
        let mut body = String::new();
        let mut closed = false;
        for line in lines.by_ref() {
            if line == END {
                closed = true;
                break;
            }
            body.push_str(line);
        }
        if !closed || body.is_empty() {
            return Err(Error::Configuration);
        }
        let der = STANDARD.decode(body).map_err(|_| Error::Configuration)?;
        if der.is_empty() || roots.iter().any(|root| root == &der) {
            return Err(Error::Configuration);
        }
        roots.push(der);
        if roots.len() > 2 {
            return Err(Error::Configuration);
        }
        if lines.peek().is_some() {
            while lines.peek().is_some_and(|line| line.trim().is_empty()) {
                lines.next();
            }
            if lines.peek().is_none() {
                return Err(Error::Configuration);
            }
        }
    }
    if roots.is_empty() {
        return Err(Error::Configuration);
    }
    roots
        .into_iter()
        .map(|der| reqwest::Certificate::from_der(&der).map_err(|_| Error::Configuration))
        .collect()
}

/// 临时持有本地 MP3。对象释放时删除该文件。开放播放前，发布方须解码并校验媒体、
/// 一起持久化三个文件并检查取消状态。
pub struct Staged {
    pub audio: TempPath,
    pub audio_bytes: u64,
    pub audio_sha256: String,
    pub timeline_json: String,
    pub quality_json: String,
    /// 将此数组原样与原文一起传给 `audio::alignment::seed`。
    pub chunk_map: String,
    pub samples: u64,
    pub duration_ms: u64,
    pub summary: Summary,
    pub verdict: String,
    pub warnings: Vec<reports::WarningInfo>,
}

fn endpoint(base: &str, http_exceptions: &str) -> Result<Url, Error> {
    let url = Url::parse(base).map_err(|_| Error::Configuration)?;
    let host = url.host_str().ok_or(Error::Configuration)?;
    let exception = http_exceptions
        .split(',')
        .any(|s| host.eq_ignore_ascii_case(s.trim()));
    if !(url.scheme() == "https" || url.scheme() == "http" && exception)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || base
            .split_once("://")
            .is_none_or(|(_, rest)| rest.starts_with('/'))
        || base.contains(['@', '\\'])
        || base.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(Error::Configuration);
    }
    Ok(url)
}

impl Client {
    /// 沿用来源注册表的 HTTPS 策略，默认禁用普通 HTTP。例外由后端显式配置，
    /// 以逗号分隔并精确匹配主机名。可额外提供含一至两份根证书的 PEM 包，
    /// 仅扩展本客户端的信任范围。
    pub fn new(
        base: &str,
        http_exceptions: &str,
        token: &str,
        extra_ca_pem: Option<&[u8]>,
    ) -> Result<Self, Error> {
        let url = endpoint(base, http_exceptions)?;
        if token.trim() != token
            || token.is_empty()
            || !token.is_ascii()
            || token.chars().any(char::is_control)
        {
            return Err(Error::Configuration);
        }
        let base = format!(
            "{}{}/v1",
            url.origin().ascii_serialization(),
            url.path().trim_end_matches('/').trim_end_matches("/v1")
        );
        let mut auth =
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::Configuration)?;
        auth.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, auth);
        let mut builder = Http::builder()
            .default_headers(headers)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(120))
            .timeout(Duration::from_secs(300));
        if let Some(pem) = extra_ca_pem {
            if url.scheme() != "https" {
                return Err(Error::Configuration);
            }
            for root in extra_roots(pem)? {
                builder = builder.add_root_certificate(root);
            }
        }
        let http = builder.build().map_err(|_| Error::Configuration)?;
        Ok(Self {
            http,
            base,
            #[cfg(test)]
            verify_gate: None,
            #[cfg(test)]
            stage_gate: None,
            #[cfg(test)]
            available_override: None,
        })
    }

    /// 查询随机生成且不存在的任务只能验证接口与鉴权，不能确认模型可用。
    pub async fn probe(&self) -> Result<(), Error> {
        let response = self
            .http
            .get(self.task_url(Uuid::new_v4())?)
            .timeout(Duration::from_secs(10))
            .header(ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(network)?;
        let headers = response.headers();
        match response.status().as_u16() {
            404 if !headers.contains_key("x-tsf-replay")
                && single(
                    headers,
                    HeaderName::from_static("x-taleshelf-speech-factory"),
                )? == Some("0.6") =>
            {
                Ok(())
            }
            status @ (401 | 403) => Err(Error::Http {
                status,
                retry_after: delay(headers),
                problem: None,
            }),
            _ => Err(Error::Protocol),
        }
    }

    pub async fn submit(
        &self,
        expected: Expected<'_>,
        section: &Section,
        wav: &[u8],
    ) -> Result<Task, Error> {
        self.dispatch_task(expected, section, Some(wav))
            .await?
            .ok_or(Error::Protocol)
    }

    pub async fn query(&self, expected: Expected<'_>, section: &Section) -> Result<Task, Error> {
        self.dispatch_task(expected, section, None)
            .await?
            .ok_or(Error::Protocol)
    }

    fn task_url(&self, id: Uuid) -> Result<String, Error> {
        if uuid4(&id.to_string()).is_none() {
            return Err(Error::InvalidInput);
        }
        Ok(format!("{}/tasks/{id}", self.base))
    }

    /// 只有成功解析响应并确认标识冲突才返回 `None`。
    /// 格式错误的响应不能证明已提交任务属于他人。
    pub(in crate::tts) async fn dispatch_task(
        &self,
        expected: Expected<'_>,
        section: &Section,
        upload: Option<&[u8]>,
    ) -> Result<Option<Task>, Error> {
        let request = if let Some(wav) = upload {
            let id = expected.id.to_string();
            if uuid4(&id).is_none() || section.config.retry_of.as_deref() == Some(&id) {
                return Err(Error::InvalidInput);
            }
            self.http
                .post(format!("{}/tasks", self.base))
                .header("Idempotency-Key", id)
                .multipart(section.form(wav)?)
        } else {
            self.http.get(self.task_url(expected.id)?)
        };
        let response = send(request).await?;
        let accepted = match response.status().as_u16() {
            202 if upload.is_some() => true,
            200 => false,
            _ => return Err(Error::Protocol),
        };
        let after = delay(response.headers());
        let task = response::task(response, section.chars).await?;
        if task.conflicts(expected)? {
            return Ok(None);
        }
        Task::validate(task, expected, section, after, accepted).map(Some)
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), Error> {
        let response = send(self.http.delete(self.task_url(id)?)).await?;
        if response.status() != 204 {
            return Err(Error::Protocol);
        }
        Ok(())
    }

    /// 原文或声音可能已经删除。删除远端任务前须在没有 `Section` 的情况下校验身份，
    /// 包括取消状态未知的 POST。即使标识不存在，也要写入删除标记阻止迟到的上传。
    pub(crate) async fn can_delete(&self, id: Uuid, expected: &str) -> Result<DeleteCheck, Error> {
        match send(self.http.get(self.task_url(id)?)).await {
            Err(Error::Http {
                problem: Some(Problem::NotFound),
                ..
            }) => Ok(DeleteCheck::NeedsFence),
            Err(Error::Http {
                problem: Some(Problem::Gone),
                ..
            }) => Ok(DeleteCheck::Terminal),
            Err(Error::Http {
                problem: Some(Problem::IdConflict),
                ..
            }) => Ok(DeleteCheck::Conflict),
            Err(e) => Err(e),
            Ok(response) if response.status() == 200 => {
                response::task(response, response::MAX_ISSUES)
                    .await?
                    .deletion(id, expected)
            }
            Ok(_) => Err(Error::Protocol),
        }
    }

    /// 始终要求已持久化的任务标识和摘要，即使最近一次查询用于恢复任务。
    pub async fn receive(
        &self,
        expected: Expected<'_>,
        section: &Section,
        task: &Task,
        directory: &Path,
    ) -> Result<Staged, Error> {
        match self
            .receive_guarded(expected, section, task, directory, || async {
                Ok::<bool, std::convert::Infallible>(true)
            })
            .await
        {
            Ok(Some(staged)) => Ok(staged),
            Ok(None) => Err(Error::Protocol),
            Err(ReceiveFailure::Factory(error)) => Err(error),
            Err(ReceiveFailure::Guard(never)) => match never {},
        }
    }

    /// 下载三份资源前，由调用方提供的检查函数在每次 HTTP 请求前重新核对租约、尝试标识、
    /// 授权和用户操作。任一检查未通过便立即停止，不再请求后续资源。
    pub async fn receive_guarded<F, Fut, E>(
        &self,
        expected: Expected<'_>,
        section: &Section,
        task: &Task,
        directory: &Path,
        mut allowed: F,
    ) -> Result<Option<Staged>, ReceiveFailure<E>>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<bool, E>>,
    {
        if expected.id != task.id || expected.request_sha256 != Some(task.request_sha256()) {
            return Err(ReceiveFailure::Factory(Error::Protocol));
        }
        let State::Succeeded(success) = task.state() else {
            return Err(ReceiveFailure::Factory(Error::Protocol));
        };
        let parts = &success.manifest.parts;
        #[cfg(test)]
        let free = match &self.available_override {
            Some(value) => value.load(std::sync::atomic::Ordering::Relaxed),
            None => fs2::available_space(directory)
                .map_err(|_| ReceiveFailure::Factory(Error::Storage))?,
        };
        #[cfg(not(test))]
        let free =
            fs2::available_space(directory).map_err(|_| ReceiveFailure::Factory(Error::Storage))?;
        let needed = parts.required_space().map_err(ReceiveFailure::Factory)?;
        if needed > free {
            return Err(ReceiveFailure::Factory(Error::InsufficientSpace));
        }
        if !allowed().await.map_err(ReceiveFailure::Guard)? {
            return Ok(None);
        }
        let directory = directory.to_path_buf();
        #[cfg(test)]
        let stage_gate = self.stage_gate.clone();
        let (file, audio) = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
            #[cfg(test)]
            if let Some(gate) = &stage_gate {
                gate.pause_blocking();
            }
            let file = tempfile::Builder::new()
                .suffix(".mp3")
                .tempfile_in(&directory)?;
            Ok::<_, std::io::Error>(file.into_parts())
        })
        .await
        .map_err(|_| ReceiveFailure::Factory(Error::Storage))?
        .map_err(|_| ReceiveFailure::Factory(Error::Storage))?;
        let mut file = File::from_std(file);
        let id = success.resource;
        // Creating the staging file may be slow. Recheck the lease, control,
        // authorization and credential immediately before the first GET.
        if !allowed().await.map_err(ReceiveFailure::Guard)? {
            return Ok(None);
        }
        self.download(id, "audio", &parts.audio, Some(&mut file))
            .await
            .map_err(ReceiveFailure::Factory)?;
        file.flush()
            .await
            .map_err(|_| ReceiveFailure::Factory(Error::Storage))?;
        file.sync_all()
            .await
            .map_err(|_| ReceiveFailure::Factory(Error::Storage))?;
        drop(file);
        if !allowed().await.map_err(ReceiveFailure::Guard)? {
            return Ok(None);
        }
        let timeline_json = self
            .download(id, "timeline", &parts.timeline, None)
            .await
            .map_err(ReceiveFailure::Factory)?;
        if !allowed().await.map_err(ReceiveFailure::Guard)? {
            return Ok(None);
        }
        let quality_json = self
            .download(id, "quality", &parts.quality, None)
            .await
            .map_err(ReceiveFailure::Factory)?;
        let input = reports::VerifyInput::new(section, task, &success.manifest);
        #[cfg(test)]
        let verify_gate = self.verify_gate.clone();
        let (checked, timeline_json, quality_json) = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            if let Some(gate) = &verify_gate {
                gate.pause_blocking();
            }
            let checked = input.verify(&timeline_json, &quality_json)?;
            Ok::<_, Error>((checked, timeline_json, quality_json))
        })
        .await
        .map_err(|_| ReceiveFailure::Factory(Error::Storage))?
        .map_err(ReceiveFailure::Factory)?;
        Ok(Some(Staged {
            audio,
            audio_bytes: parts.audio.bytes,
            audio_sha256: parts.audio.sha256.clone(),
            timeline_json,
            quality_json,
            chunk_map: checked.map,
            samples: checked.samples,
            duration_ms: success.manifest.duration_ms,
            summary: checked.summary,
            verdict: checked.verdict,
            warnings: checked.warnings,
        }))
    }

    async fn download(
        &self,
        id: Uuid,
        part: &str,
        meta: &task::Part,
        mut file: Option<&mut File>,
    ) -> Result<String, Error> {
        let request = self
            .http
            .get(format!("{}/resources/{id}?part={part}", self.base))
            .timeout(Duration::from_secs(4 * 3600));
        let mut response = send(request).await?;
        let h = response.headers();
        check_type(
            h,
            if file.is_some() {
                "audio/mpeg"
            } else {
                "application/json"
            },
        )?;
        if response.status() != 200
            || h.contains_key(TRANSFER_ENCODING)
            || single(h, CONTENT_LENGTH)?.and_then(|s| s.parse::<u64>().ok()) != Some(meta.bytes)
        {
            return Err(Error::Protocol);
        }
        let mut hash = Sha256::new();
        let mut remaining = meta.bytes;
        let mut json = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .ok_or(Error::Integrity)?;
            hash.update(&chunk);
            if let Some(out) = &mut file {
                out.write_all(&chunk).await.map_err(|_| Error::Storage)?;
            } else {
                json.extend_from_slice(&chunk);
            }
        }
        if remaining != 0 || format!("{:x}", hash.finalize()) != meta.sha256 {
            return Err(Error::Integrity);
        }
        String::from_utf8(json).map_err(|_| Error::Protocol)
    }
}
