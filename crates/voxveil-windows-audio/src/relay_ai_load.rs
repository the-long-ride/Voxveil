use std::sync::{Arc, Condvar, Mutex};
use voxveil_ai::{live::SharedWindowEngine, player::AiPlaybackConfig, WindowedAi};

pub(crate) struct SharedAiLoad {
    config: AiPlaybackConfig,
    rate: u32,
    log_path: Option<std::path::PathBuf>,
    state: Mutex<Option<Result<SharedWindowEngine, String>>>,
    ready: Condvar,
}

impl SharedAiLoad {
    pub(crate) fn start(
        config: AiPlaybackConfig,
        rate: u32,
        log_path: Option<std::path::PathBuf>,
    ) -> Arc<Self> {
        let shared = Arc::new(Self {
            config,
            rate,
            log_path,
            state: Mutex::new(None),
            ready: Condvar::new(),
        });
        Self::spawn_load(&shared);
        shared
    }

    fn spawn_load(shared: &Arc<Self>) {
        let loading = Arc::clone(shared);
        let config = shared.config.clone();
        let rate = shared.rate;
        std::thread::spawn(move || {
            let result = WindowedAi::load(config.model, rate, &config.directory, &config.runtime)
                .map(SharedWindowEngine::new)
                .map_err(|e| format!("AI runtime/model load failed: {e:?}"));
            let outcome = match &result {
                Ok(_) => "completed",
                Err(error) => error.as_str(),
            };
            crate::relay_ai_log::event(
                loading.log_path.as_deref(),
                &format!("AI model preload {outcome}"),
                "preparing relay inference",
            );
            if let Ok(mut state) = loading.state.lock() {
                *state = Some(result);
                loading.ready.notify_all();
            }
        });
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.state
            .lock()
            .map(|state| matches!(&*state, Some(Ok(_))))
            .unwrap_or(false)
    }

    pub(crate) fn wait_ready(self: &Arc<Self>) -> Result<SharedWindowEngine, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "AI model load state was poisoned".to_string())?;
        loop {
            match state.as_ref() {
                Some(Ok(engine)) => return Ok(engine.clone()),
                Some(Err(error)) => {
                    let error = error.clone();
                    *state = None;
                    drop(state);
                    Self::spawn_load(self);
                    return Err(error);
                }
                None => {
                    state = self
                        .ready
                        .wait(state)
                        .map_err(|_| "AI model load state was poisoned".to_string())?;
                }
            }
        }
    }
}
