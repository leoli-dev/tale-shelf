mod control;
mod minimax;
mod stt;
mod tone;
mod voicestudio;
mod xai;
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};
use tokio::sync::Mutex;
#[derive(Default)]
pub struct Target {
    offline: bool,
    latency_ms: u64,
    failures: VecDeque<(String, u32)>,
    seconds_per_char: Option<f64>,
    last_model: Option<String>,
    /// 覆盖模拟识别服务的转写文本，留空时使用内置样例。
    text: String,
}
#[derive(Default)]
pub struct Data {
    targets: HashMap<String, Target>,
    requests: VecDeque<Value>,
    /// 保存通过 `/v1/voice_clone` 创建的 MiniMax 克隆记录，在 `voice_cloning[]` 中返回，
    /// 供验证听书架的目录过滤。
    cloned_voices: Vec<String>,
    /// 通过 `POST /profiles` 创建的 VoiceStudio 声音配置。
    vs_profiles: Vec<Value>,
    /// 用上传计数器直接验证每次应当只上传一次的场景。
    minimax_uploads: usize,
    vs_profile_uploads: usize,
}
#[derive(Clone)]
pub struct State {
    data: Arc<Mutex<Data>>,
    key: Arc<String>,
    tones: Arc<tokio::sync::Semaphore>,
}
struct Listener {
    socket: tokio::net::TcpListener,
    state: State,
    target: &'static str,
}
impl axum::serve::Listener for Listener {
    type Io = tokio::net::TcpStream;
    type Addr = std::net::SocketAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.socket.accept().await {
                Ok((socket, addr)) => {
                    if self
                        .state
                        .data
                        .lock()
                        .await
                        .targets
                        .get(self.target)
                        .is_some_and(|t| t.offline)
                    {
                        drop(socket);
                        continue;
                    }
                    return (socket, addr);
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
            }
        }
    }
    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.socket.local_addr()
    }
}
#[tokio::main]
async fn main() {
    let state = State {
        data: Arc::new(Mutex::new(Data::default())),
        key: Arc::new(std::env::var("MOCK_KEY").unwrap_or("mock-key".into())),
        tones: Arc::new(tokio::sync::Semaphore::new(4)),
    };
    let listener = Listener {
        socket: tokio::net::TcpListener::bind("0.0.0.0:8101").await.unwrap(),
        state: state.clone(),
        target: "minimax",
    };
    let control = tokio::net::TcpListener::bind("0.0.0.0:8199").await.unwrap();
    let xai_listener = Listener {
        socket: tokio::net::TcpListener::bind("0.0.0.0:8102").await.unwrap(),
        state: state.clone(),
        target: "xai",
    };
    let xai_api = axum::Router::new()
        .route("/v1/tts", axum::routing::post(xai::synthesize))
        .route("/v1/tts/voices", axum::routing::get(xai::voices))
        .route("/v1/custom-voices", axum::routing::get(xai::custom))
        .layer(axum::extract::DefaultBodyLimit::max(128 * 1024))
        .layer(axum::middleware::from_fn(close_connection))
        .with_state(state.clone());
    let api = axum::Router::new()
        .route(
            "/v1/audio/transcriptions",
            axum::routing::post(stt::transcribe),
        )
        .route("/v1/get_voice", axum::routing::post(minimax::voices))
        .route("/v1/t2a_v2", axum::routing::post(minimax::synthesize))
        // Clone sources may be up to 20 MB (WAV) before or after transcoding.
        .route("/v1/files/upload", axum::routing::post(minimax::upload))
        .route("/v1/voice_clone", axum::routing::post(minimax::clone_voice))
        .layer(axum::extract::DefaultBodyLimit::max(24 * 1024 * 1024))
        .layer(axum::middleware::from_fn(close_connection))
        .with_state(state.clone());
    let controls = axum::Router::new()
        .route("/__mock/state", axum::routing::post(control::update))
        .route("/__mock/requests", axum::routing::get(control::requests))
        .route("/__mock/reset", axum::routing::post(control::reset))
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024))
        .with_state(state.clone());
    let vs_listener = Listener {
        socket: tokio::net::TcpListener::bind("0.0.0.0:3901").await.unwrap(),
        state: state.clone(),
        target: "voicestudio",
    };
    let vs_api = axum::Router::new()
        .route("/health", axum::routing::get(voicestudio::health))
        .route(
            "/.well-known/voicestudio-speech",
            axum::routing::get(voicestudio::discovery),
        )
        .route("/v1/models", axum::routing::get(voicestudio::models))
        .route("/v1/audio/voices", axum::routing::get(voicestudio::voices))
        .route(
            "/v1/audio/speech",
            axum::routing::post(voicestudio::synthesize),
        )
        // Lazy clone-profile registration uploads the reference WAV.
        .route(
            "/profiles",
            axum::routing::post(voicestudio::create_profile),
        )
        .layer(axum::extract::DefaultBodyLimit::max(24 * 1024 * 1024))
        .layer(axum::middleware::from_fn(close_connection))
        .with_state(state.clone());
    let stt_listener = Listener {
        socket: tokio::net::TcpListener::bind("0.0.0.0:8103").await.unwrap(),
        state: state.clone(),
        target: "stt",
    };
    let stt_api = axum::Router::new()
        .route(
            "/v1/audio/transcriptions",
            axum::routing::post(stt::transcribe),
        )
        .layer(axum::extract::DefaultBodyLimit::max(10 * 1024 * 1024))
        .layer(axum::middleware::from_fn(close_connection))
        .with_state(state);
    let (a, b, c, d, e) = tokio::join!(
        axum::serve(listener, api),
        axum::serve(control, controls),
        axum::serve(xai_listener, xai_api),
        axum::serve(vs_listener, vs_api),
        axum::serve(stt_listener, stt_api)
    );
    a.unwrap();
    b.unwrap();
    c.unwrap();
    d.unwrap();
    e.unwrap();
}
async fn close_connection(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        axum::http::header::CONNECTION,
        axum::http::HeaderValue::from_static("close"),
    );
    response
}
