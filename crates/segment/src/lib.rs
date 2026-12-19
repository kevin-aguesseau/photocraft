//! Finding things in a picture by name: "the red car", "hair", "sky".
//!
//! The engine asks a [`Finder`] and works without one. [`sam3`] (the `sam3` feature, native only) is the
//! finder there is: SAM 3 on this computer, when its files are. Nothing is sent anywhere.

use std::ops::ControlFlow;

#[cfg(all(feature = "sam3", not(target_arch = "wasm32")))]
pub mod sam3;

/// Cells along each side of a [`Found::logits`] grid.
pub const GRID: usize = 288;

/// An 8-bit RGB picture, row by row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// One thing found in a picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// How sure the finder is, 0 to 1.
    pub score: f32,
    /// [`GRID`]² cells over the picture, stretched to a square: above 0 is inside, and further from 0 is surer.
    pub logits: Vec<f32>,
}

impl Found {
    /// The share of the picture it covers, and its box as fractions of the picture (x0, y0, x1, y1).
    /// `None` when it covers nothing.
    pub fn extent(&self) -> Option<(f32, [f32; 4])> {
        let (mut n, mut x0, mut y0, mut x1, mut y1) = (0usize, GRID, GRID, 0usize, 0usize);
        for (i, _) in self.logits.iter().enumerate().filter(|(_, l)| **l > 0.0) {
            let (x, y) = (i % GRID, i / GRID);
            (n, x0, y0, x1, y1) = (n + 1, x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
        let at = |v: usize| v as f32 / GRID as f32;
        (n > 0).then(|| (n as f32 / (GRID * GRID) as f32, [at(x0), at(y0), at(x1), at(y1)]))
    }
}

/// What a finder is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Reading the model in, the first time or after a long rest.
    Loading,
    /// Studying the picture, once per picture.
    Studying,
    /// Looking for what was named.
    Finding,
}

/// Why nothing came back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    /// In words for the person.
    Failed(String),
}

/// Told how far each stage is (0 to 1); breaking stops the work soon after.
pub type Watch<'a> = &'a dyn Fn(Stage, f32) -> ControlFlow<()>;

/// Finds things by name.
pub trait Finder: Send + Sync {
    /// Whether it can be asked now. Cheap: menus ask every frame.
    fn ready(&self) -> bool;

    /// Every instance of each of `names` in `picture`, surest first.
    fn find(&self, picture: &Picture, names: &[&str], watch: Watch) -> Result<Vec<Vec<Found>>, Failure>;
}
