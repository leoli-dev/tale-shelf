#[cfg(not(test))]
mod acoustics;
#[cfg(test)]
pub(crate) mod acoustics;
pub mod align;
pub(crate) mod alignment;
#[cfg(test)]
pub(crate) mod alignment_cases;
#[cfg(test)]
mod alignment_tests;
pub mod audio_timings;
mod defaults;
mod factory_quality;
pub mod merge;
mod playback;
pub(crate) mod renditions;
pub(crate) mod serve;
pub(crate) mod speech;
pub mod speech_text;
pub mod subtitle;
pub(crate) mod timings;

pub(crate) fn routes(state: crate::library::LibraryState) -> axum::Router {
    renditions::routes()
        .merge(factory_quality::routes())
        .merge(defaults::routes())
        .merge(playback::routes())
        .merge(timings::routes())
        .merge(alignment::routes())
        .merge(acoustics::routes())
        .route("/api/v1/audio/{id}/file", axum::routing::get(serve::file))
        .with_state(state)
}
