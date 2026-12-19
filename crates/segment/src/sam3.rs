//! SAM 3 (Segment Anything with Concepts, Meta, 2025) on this computer: a phrase selects every instance
//! of what it names. On a Mac it runs on the GPU through Metal, elsewhere on the CPU.
//!
//! The slow part, a 32-layer ViT, runs once per picture; each phrase then reuses its features. The model
//! holds several GB, so it goes after [`REST`] without a question.
//!
//! The weights are not part of PhotoCraft: they are the `facebook/sam3` checkpoint (SAM License, Meta), read
//! from a folder the person put them in.
//!
//! The model's code (the modules below) is Rust from LightCraft (`crates/segment`), ported there from Hugging
//! Face Transformers; both Apache-2.0, see `NOTICE`. This module is PhotoCraft's own.

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::ControlFlow;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;

use crate::{Failure, Finder, Found, Picture, Stage, Watch};

mod clip;
mod cpu;
mod detector;
mod neck;
mod nn;
mod pixels;
mod tokenizer;
mod vit;
mod weights;

/// The least sure an instance may be (the reference's default).
const SURE: f32 = 0.5;
/// How long the model stays in memory without a question.
pub const REST: Duration = Duration::from_secs(10 * 60);
/// Pictures whose features are kept (about 200 MB each).
const PICTURES: usize = 2;
/// The files of a model folder.
const WEIGHTS: &str = "model.safetensors";
const FILES: [&str; 3] = [WEIGHTS, "vocab.json", "merges.txt"];
/// How long a look at the folders counts.
const LOOKED: Duration = Duration::from_secs(2);

#[derive(Debug)]
enum Error {
    /// The model's own failure: on the GPU, the CPU may still run it.
    Candle(candle_core::Error),
    /// Anything else, such as a damaged file.
    Model(String),
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Candle(e) => e.fmt(f),
            Error::Model(e) => f.write_str(e),
            Error::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl From<candle_core::Error> for Error {
    fn from(e: candle_core::Error) -> Self {
        Error::Candle(e)
    }
}

type Result<T> = std::result::Result<T, Error>;
/// Told how much of a stage is done (0 to 1); its error ends the work.
type Step<'a> = &'a dyn Fn(f32) -> Result<()>;

/// Whether `dir` holds the model's files.
pub fn is_model_dir(dir: &Path) -> bool {
    FILES.iter().all(|f| dir.join(f).is_file())
}

/// The model, loaded.
struct Model {
    device: Device,
    backbone: vit::Vit,
    detector: detector::Detector,
    tokenizer: tokenizer::Tokenizer,
    /// By the picture's hash, the latest last.
    pictures: VecDeque<(u64, detector::Features)>,
}

impl Model {
    fn load(dir: &Path, device: Device, step: Step) -> Result<Self> {
        let weights = weights::Weights::open(&dir.join(WEIGHTS))?;
        if weights.has_prefix("detector.backbone.") {
            return Err(Error::Model(format!("{WEIGHTS} is Meta's original file; it has to be the one in Hugging Face format, from facebook/sam3")));
        }
        let vb = VarBuilder::from_backend(Box::new(weights::Backend(weights)), DType::F32, device.clone());
        // The backbone is about the first two thirds of what is read.
        let backbone = vit::Vit::new(vb.pp("detector_model.vision_encoder.backbone"), &|f| step(f * 0.66))?;
        step(0.66)?;
        let detector = detector::Detector::new(vb.pp("detector_model"))?;
        Ok(Self { device, backbone, detector, tokenizer: tokenizer::Tokenizer::load(dir)?, pictures: VecDeque::new() })
    }

    fn study(&mut self, picture: &Picture, step: Step) -> Result<()> {
        let mut hasher = DefaultHasher::new();
        picture.hash(&mut hasher);
        let key = hasher.finish();
        if let Some(at) = self.pictures.iter().position(|(k, _)| *k == key) {
            let known = self.pictures.remove(at);
            self.pictures.extend(known);
            return Ok(());
        }
        let px = pixels::preprocess(&picture.rgb, picture.width, picture.height, vit::IMAGE)?;
        let px = Tensor::from_vec(px, (1, 3, vit::IMAGE, vit::IMAGE), &self.device)?;
        let features = self.detector.features(&self.backbone.forward(&px, step)?)?;
        self.device.synchronize()?;
        if self.pictures.len() >= PICTURES {
            self.pictures.pop_front();
        }
        self.pictures.push_back((key, features));
        Ok(())
    }

    /// In the picture studied last.
    fn find(&self, name: &str) -> Result<Vec<Found>> {
        let (_, features) = self.pictures.back().ok_or_else(|| Error::Model("no picture".into()))?;
        let (ids, valid) = self.tokenizer.encode(name);
        detector::instances(&self.detector.predict(features, &ids, &valid)?, SURE)
    }
}

#[derive(Default)]
struct State {
    model: Option<Model>,
    /// The GPU failed on it: the CPU, until the app restarts.
    cpu: bool,
    used: Option<Instant>,
    /// A thread waits to let the model go.
    minded: bool,
}

/// SAM 3 from the first of some folders that holds it. Clones share one model.
#[derive(Clone)]
pub struct Sam3 {
    dirs: Arc<[PathBuf]>,
    looked: Arc<Mutex<Option<(Instant, bool)>>>,
    state: Arc<Mutex<State>>,
}

impl Sam3 {
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self { dirs: dirs.into(), looked: Arc::default(), state: Arc::default() }
    }

    fn dir(&self) -> Option<&PathBuf> {
        self.dirs.iter().find(|d| is_model_dir(d))
    }

    /// The state, once no other question is being answered.
    fn wait(&self, go_on: &dyn Fn(Stage, f32) -> Result<()>) -> Result<MutexGuard<'_, State>> {
        loop {
            match self.state.try_lock() {
                Ok(s) => return Ok(s),
                Err(TryLockError::Poisoned(s)) => return Ok(s.into_inner()),
                Err(TryLockError::WouldBlock) => {}
            }
            go_on(Stage::Loading, 0.0)?;
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Let the model go once it has rested.
    fn mind(&self, state: &mut State) {
        state.used = Some(Instant::now());
        if state.minded {
            return;
        }
        let shared = Arc::downgrade(&self.state);
        let minder = move || {
            let mut left = REST;
            loop {
                std::thread::sleep(left);
                let Some(state) = shared.upgrade() else { return };
                let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                left = REST.saturating_sub(state.used.map_or(REST, |u| u.elapsed()));
                if left.is_zero() {
                    state.model = None;
                    state.minded = false;
                    return;
                }
            }
        };
        state.minded = std::thread::Builder::new().name("sam3-rest".into()).spawn(minder).is_ok();
    }
}

fn answer(state: &mut State, dir: &Path, picture: &Picture, names: &[&str], go_on: &dyn Fn(Stage, f32) -> Result<()>) -> Result<Vec<Vec<Found>>> {
    let model = match &mut state.model {
        Some(m) => m,
        none => {
            go_on(Stage::Loading, 0.0)?;
            none.insert(Model::load(dir, device(state.cpu), &|f| go_on(Stage::Loading, f))?)
        }
    };
    model.study(picture, &|f| go_on(Stage::Studying, f))?;
    let mut found = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        go_on(Stage::Finding, i as f32 / names.len() as f32)?;
        found.push(model.find(name)?);
    }
    Ok(found)
}

/// The GPU on a Mac, unless it is ruled out; else the CPU.
fn device(cpu: bool) -> Device {
    #[cfg(target_os = "macos")]
    if !cpu && let Ok(Ok(d)) = std::panic::catch_unwind(|| Device::new_metal(0)) {
        return d;
    }
    let _ = cpu;
    Device::Cpu
}

impl Finder for Sam3 {
    fn ready(&self) -> bool {
        let mut looked = self.looked.lock().unwrap_or_else(PoisonError::into_inner);
        match *looked {
            Some((at, there)) if at.elapsed() < LOOKED => there,
            _ => looked.insert((Instant::now(), self.dir().is_some())).1,
        }
    }

    fn find(&self, picture: &Picture, names: &[&str], watch: Watch) -> std::result::Result<Vec<Vec<Found>>, Failure> {
        let go_on = |stage: Stage, f: f32| match watch(stage, f) {
            ControlFlow::Continue(()) => Ok(()),
            ControlFlow::Break(()) => Err(Error::Cancelled),
        };
        let dir = self.dir().ok_or_else(|| Failure::Failed("the SAM 3 model isn't on this computer".into()))?;
        let mut state = self.wait(&go_on).map_err(|_| Failure::Cancelled)?;
        loop {
            // A panic inside candle must not take the app's job thread with it, nor leave half a model.
            let state = &mut *state;
            let done = std::panic::catch_unwind(AssertUnwindSafe(|| answer(state, dir, picture, names, &go_on)));
            let (why, gpu_may_be_why) = match done {
                Ok(Ok(found)) => {
                    self.mind(state);
                    return Ok(found);
                }
                Ok(Err(Error::Cancelled)) => {
                    self.mind(state);
                    return Err(Failure::Cancelled);
                }
                Ok(Err(Error::Model(e))) => (e, false),
                Ok(Err(Error::Candle(e))) => (e.to_string(), true),
                Err(_) => ("it stopped unexpectedly".to_string(), true),
            };
            state.model = None;
            if gpu_may_be_why && !state.cpu && cfg!(target_os = "macos") {
                log::warn!("SAM 3 failed on the GPU ({why}); using the CPU from now on");
                state.cpu = true;
                continue;
            }
            return Err(Failure::Failed(format!("SAM 3 failed: {why}")));
        }
    }
}
