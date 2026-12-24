//! Чистые правила консенсуса Cynix (NXC).
//!
//! Только детерминированные функции: целые числа, никакого ввода-вывода,
//! времени, случайности и `f32`/`f64` (запрещено линтом `clippy::float_arithmetic`).
//! Каждое правило ссылается на раздел `docs/spec/SPEC.md`.

pub mod algo;
pub mod amount;
pub mod bond;
pub mod chainwork;
pub mod emission;
pub mod fee;
pub mod history;
pub mod lwma;
pub mod params;
pub mod split;
pub mod timestamp;
pub mod vault;
pub mod versionbits;

pub use amount::{COIN, format_atoms};
pub use params::Params;
