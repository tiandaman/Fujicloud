//! Sharing the PC between the background analyses (smart search, faces,
//! pets and reading text), so each PC gets the split that suits it.
//!
//! **The graphics card.** When there is one and it's allowed, the heaviest
//! models go to it, as many as it has room for:
//! - its own 4 GB or more: smart search, faces and pets;
//! - 1.5–4 GB: smart search and pets (faces too on a low-end processor);
//! - built into the processor (sharing its memory): smart search, and pets
//!   on a low-end processor, where even that is a gain.
//!
//! Reading text stays on the processor: its small models see a different
//! picture shape every time, which DirectML handles badly. A model that
//! fails to start on the card runs on the processor instead.
//!
//! **The processor.** One or two processors are kept for the window,
//! copying and decoding; the rest are shared between the analyses switched
//! on and not on the card, faces getting twice the others' share (two
//! models, and a library of people gives them the most to do). Measured on
//! 4 cores with 175 photos (`examples/library_bench`): 352 ms a photo for
//! all three this way, 386 ms with smart search on half, and 493 ms taking
//! turns on all but one processor each, as one model gains little from a
//! second and third thread.
//!
//! - **Low-end** (4 processors or fewer, or under 8 GB): everything side by
//!   side on what's left after one for the window; with under 7 GB, one
//!   analysis at a time, so their models aren't all in memory together.
//! - **Mid-range**: side by side, one processor kept back.
//! - **High-end** (12 processors or more and 16 GB): two or more kept back,
//!   and a share bigger than one model can use (past 4–8 threads) is spent
//!   on extra copies of it, each working on another photo.

use std::sync::atomic::{AtomicBool, Ordering};

use fuji_core::embed::{Device, Run};
use fuji_core::hardware::Hardware;
use parking_lot::{Mutex, MutexGuard};
use serde::Serialize;

use crate::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Analysis {
    SmartSearch,
    Faces,
    Pets,
    Text,
}

pub const ALL: [Analysis; 4] = [
    Analysis::SmartSearch,
    Analysis::Faces,
    Analysis::Pets,
    Analysis::Text,
];

impl Analysis {
    fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Analysis::SmartSearch => "smart search",
            Analysis::Faces => "faces",
            Analysis::Pets => "pets",
            Analysis::Text => "text",
        }
    }

    fn weight(self) -> usize {
        match self {
            Analysis::Faces => 2,
            _ => 1,
        }
    }
}

/// How much processor the PC has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Low,
    Medium,
    High,
}

pub fn tier(hw: &Hardware) -> Tier {
    if hw.processors <= 4 || hw.memory_gb < 7.5 {
        Tier::Low
    } else if hw.processors >= 12 && hw.memory_gb >= 15.0 {
        Tier::High
    } else {
        Tier::Medium
    }
}

/// What kind of graphics card the PC has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Card {
    None,
    /// Built into the processor, sharing the PC's memory.
    Shared,
    /// Its own memory, but not much.
    Modest,
    Strong,
}

pub fn card(hw: &Hardware) -> Card {
    match (&hw.gpu, hw.gpu_memory_gb) {
        (None, _) => Card::None,
        (Some(_), gb) if gb >= 3.8 => Card::Strong,
        (Some(_), gb) if gb >= 1.5 => Card::Modest,
        _ => Card::Shared,
    }
}

/// Whether an analysis belongs on this PC's graphics card.
pub fn suits_card(analysis: Analysis, hw: &Hardware) -> bool {
    let low = tier(hw) == Tier::Low;
    match (analysis, card(hw)) {
        (_, Card::None) | (Analysis::Text, _) => false,
        (Analysis::SmartSearch, _) => true,
        (Analysis::Pets, Card::Strong | Card::Modest) => true,
        (Analysis::Pets, Card::Shared) => low,
        (Analysis::Faces, Card::Strong) => true,
        (Analysis::Faces, Card::Modest) => low,
        (Analysis::Faces, Card::Shared) => false,
    }
}

/// Analyses run side by side, unless memory is short.
pub fn together(hw: &Hardware) -> bool {
    hw.memory_gb >= 7.0 || hw.memory_gb <= 0.0
}

/// What's switched on, and whether the graphics card may be used.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wanted {
    pub on: [bool; 4],
    pub card: bool,
    /// Analyses whose models didn't start on the card this session.
    pub card_failed: [bool; 4],
}

impl Wanted {
    fn on_card(&self, analysis: Analysis, hw: &Hardware) -> bool {
        self.card && !self.card_failed[analysis.index()] && suits_card(analysis, hw)
    }
}

/// One model gains little past this many threads; a bigger share goes on
/// another copy of it.
const PER_COPY: usize = 4;
const MOST_THREADS: usize = 8;
/// Smart search works on photos in batches, which do keep more threads busy.
const MOST_THREADS_SMART: usize = 16;

/// Where an analysis runs, on how many threads and copies.
pub fn plan(analysis: Analysis, hw: &Hardware, wanted: &Wanted) -> Run {
    if wanted.on_card(analysis, hw) {
        return Run {
            device: Device::Gpu(None),
            threads: 2,
            copies: 1,
        };
    }
    let n = hw.processors.max(1);
    let tier = tier(hw);
    let kept = match tier {
        Tier::Low | Tier::Medium => 1,
        Tier::High => 2 + n / 16,
    };
    let budget = n.saturating_sub(kept).max(1);
    let sharing = if together(hw) {
        ALL.iter()
            .filter(|&&a| wanted.on[a.index()] && !wanted.on_card(a, hw))
            .map(|a| a.weight())
            .sum::<usize>()
    } else {
        0
    }
    .max(analysis.weight());
    let share = ((budget * analysis.weight()) as f32 / sharing as f32)
        .round()
        .max(1.0) as usize;
    if analysis == Analysis::SmartSearch {
        return Run::cpu(share.min(MOST_THREADS_SMART));
    }
    let copies = match tier {
        Tier::High => (share / PER_COPY).clamp(1, 3),
        _ => 1,
    };
    Run {
        device: Device::Cpu,
        threads: (share / copies).clamp(1, MOST_THREADS),
        copies,
    }
}

static CARD_FAILED: Mutex<[bool; 4]> = Mutex::new([false; 4]);

/// What's wanted now, from the settings.
pub fn wanted(state: &AppState) -> Wanted {
    let s = state.settings.read();
    let mut card_failed = *CARD_FAILED.lock();
    card_failed[Analysis::SmartSearch.index()] |= state.smart.card_failed();
    Wanted {
        on: [s.smart_search, s.faces, s.pets, s.read_text],
        card: s.smart_gpu,
        card_failed,
    }
}

/// Where an analysis runs on this PC now.
pub fn run_for(state: &AppState, analysis: Analysis) -> Run {
    plan(analysis, &state.hardware, &wanted(state))
}

/// Where an analysis runs on this PC's processor (when the card isn't used).
pub fn cpu_run(state: &AppState, analysis: Analysis) -> Run {
    let mut wanted = wanted(state);
    wanted.card_failed[analysis.index()] = true;
    plan(analysis, &state.hardware, &wanted)
}

/// Lets every analysis try the graphics card again (it was switched off and
/// on, or a driver updated).
pub fn retry_card() {
    *CARD_FAILED.lock() = [false; 4];
}

/// Loads an analysis's models where they belong, on the processor if the
/// graphics card won't start them.
pub fn load<T>(
    state: &AppState,
    analysis: Analysis,
    load: impl Fn(Run) -> Result<T, fuji_core::Error>,
) -> Result<T, String> {
    let run = run_for(state, analysis);
    match load(run) {
        Ok(models) => {
            log::info!("{}: running on {}", analysis.name(), describe(run));
            Ok(models)
        }
        Err(e) if run.device.is_gpu() => {
            log::warn!(
                "{}: the graphics card didn't start its models ({e}); using the processor instead",
                analysis.name()
            );
            CARD_FAILED.lock()[analysis.index()] = true;
            let run = run_for(state, analysis);
            let models = load(run).map_err(|e| e.to_string())?;
            log::info!("{}: running on {}", analysis.name(), describe(run));
            Ok(models)
        }
        Err(e) => Err(e.to_string()),
    }
}

fn describe(run: Run) -> String {
    match run.device {
        Device::Gpu(_) => "the graphics card".into(),
        Device::Cpu if run.copies > 1 => format!(
            "{} copies of its models, {} threads each",
            run.copies, run.threads
        ),
        Device::Cpu => format!("{} threads", run.threads),
    }
}

static TURN: Mutex<()> = Mutex::new(());
static WAITING: AtomicBool = AtomicBool::new(false);

/// On a PC short of memory, the analyses take turns: this waits for the
/// others to finish. Holding the guard is the analysis's turn.
pub fn turn(state: &AppState) -> Option<MutexGuard<'static, ()>> {
    if together(&state.hardware) {
        return None;
    }
    if let Some(guard) = TURN.try_lock() {
        return Some(guard);
    }
    if !WAITING.swap(true, Ordering::Relaxed) {
        log::info!("analysis: little memory, so analyses take turns");
    }
    Some(TURN.lock())
}

/// How this PC's analyses are split, for Settings.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Split {
    pub tier: Tier,
    pub card: Card,
    pub together: bool,
    pub analyses: Vec<Placed>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Placed {
    pub analysis: Analysis,
    pub on: bool,
    pub on_card: bool,
    pub card_failed: bool,
    pub threads: usize,
    pub copies: usize,
}

pub fn split(state: &AppState) -> Split {
    let hw = &state.hardware;
    let wanted = wanted(state);
    Split {
        tier: tier(hw),
        card: card(hw),
        together: together(hw),
        analyses: ALL
            .iter()
            .map(|&a| {
                let run = plan(a, hw, &wanted);
                Placed {
                    analysis: a,
                    on: wanted.on[a.index()],
                    on_card: run.device.is_gpu(),
                    card_failed: wanted.card && wanted.card_failed[a.index()],
                    threads: run.threads,
                    copies: run.copies,
                }
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(processors: usize, memory_gb: f32, gpu_memory_gb: Option<f32>) -> Hardware {
        Hardware {
            processors,
            memory_gb,
            gpu: gpu_memory_gb.map(|_| "card".into()),
            gpu_memory_gb: gpu_memory_gb.unwrap_or(0.0),
        }
    }

    fn all_on(card: bool) -> Wanted {
        Wanted {
            on: [true; 4],
            card,
            card_failed: [false; 4],
        }
    }

    fn cpu(threads: usize, copies: usize) -> Run {
        Run {
            device: Device::Cpu,
            threads,
            copies,
        }
    }

    const GPU: Run = Run {
        device: Device::Gpu(None),
        threads: 2,
        copies: 1,
    };

    fn plans(hw: &Hardware, wanted: &Wanted) -> [Run; 4] {
        ALL.map(|a| plan(a, hw, wanted))
    }

    #[test]
    fn the_tiers() {
        assert_eq!(tier(&pc(4, 16.0, None)), Tier::Low);
        assert_eq!(tier(&pc(8, 6.0, None)), Tier::Low);
        assert_eq!(tier(&pc(8, 16.0, None)), Tier::Medium);
        assert_eq!(tier(&pc(12, 8.0, None)), Tier::Medium);
        assert_eq!(tier(&pc(16, 32.0, None)), Tier::High);
    }

    #[test]
    fn a_low_end_laptop_shares_three_processors() {
        // 4 threads, 8 GB, no graphics card: one kept for the window.
        let [smart, faces, pets, text] = plans(&pc(4, 7.8, None), &all_on(true));
        assert_eq!(faces, cpu(1, 1));
        assert_eq!([smart, pets, text], [cpu(1, 1); 3]);
        // Faces alone get all three.
        let mut only_faces = all_on(true);
        only_faces.on = [false, true, false, false];
        assert_eq!(
            plan(Analysis::Faces, &pc(4, 7.8, None), &only_faces),
            cpu(3, 1)
        );
    }

    #[test]
    fn short_of_memory_they_take_turns_on_everything() {
        let hw = pc(4, 4.0, None);
        assert!(!together(&hw));
        assert_eq!(plan(Analysis::Faces, &hw, &all_on(true)), cpu(3, 1));
        assert_eq!(plan(Analysis::Text, &hw, &all_on(true)), cpu(3, 1));
    }

    #[test]
    fn a_mid_range_pc() {
        // 8 threads, 16 GB: 7 shared, faces twice the others.
        let [smart, faces, pets, text] = plans(&pc(8, 15.8, None), &all_on(true));
        assert_eq!(faces, cpu(3, 1));
        assert_eq!([smart, pets, text], [cpu(1, 1); 3]);
    }

    #[test]
    fn a_high_end_pc_runs_extra_copies() {
        // 32 threads, 64 GB: 4 kept back, 28 shared.
        let [smart, faces, pets, text] = plans(&pc(32, 64.0, None), &all_on(true));
        assert_eq!(faces, cpu(5, 2));
        assert_eq!(smart, cpu(6, 1));
        assert_eq!([pets, text], [cpu(6, 1); 2]);
        // Text alone: three copies on 8 threads each.
        let mut only_text = all_on(true);
        only_text.on = [false, false, false, true];
        assert_eq!(
            plan(Analysis::Text, &pc(32, 64.0, None), &only_text),
            cpu(8, 3)
        );
        // 16 threads: 13 shared, too few for a second copy of anything.
        let [smart, faces, pets, text] = plans(&pc(16, 32.0, None), &all_on(true));
        assert_eq!(faces, cpu(5, 1));
        assert_eq!([smart, pets, text], [cpu(3, 1); 3]);
    }

    #[test]
    fn a_strong_card_takes_the_heavy_models() {
        // A gaming laptop: 16 threads, an 8 GB card.
        let hw = pc(16, 32.0, Some(8.0));
        let [smart, faces, pets, text] = plans(&hw, &all_on(true));
        assert_eq!([smart, faces, pets], [GPU; 3]);
        // Text has the processor to itself: 13 threads, as three copies.
        assert_eq!(text, cpu(4, 3));
        // Not allowed to use the card: back to sharing the processor.
        let [_, faces, _, _] = plans(&hw, &all_on(false));
        assert_eq!(faces, cpu(5, 1));
    }

    #[test]
    fn a_small_card_takes_what_it_has_room_for() {
        // 8 threads, 16 GB and a 2 GB card: smart search and pets on it.
        let hw = pc(8, 15.8, Some(2.0));
        let [smart, faces, pets, text] = plans(&hw, &all_on(true));
        assert_eq!([smart, pets], [GPU; 2]);
        assert_eq!(faces, cpu(5, 1));
        assert_eq!(text, cpu(2, 1));
        // On a low-end processor faces go to the card too.
        let [_, faces, _, _] = plans(&pc(4, 7.8, Some(2.0)), &all_on(true));
        assert_eq!(faces, GPU);
    }

    #[test]
    fn graphics_built_into_the_processor() {
        let mid = pc(8, 15.8, Some(0.1));
        let [smart, faces, pets, _] = plans(&mid, &all_on(true));
        assert_eq!(smart, GPU);
        assert!(!faces.device.is_gpu() && !pets.device.is_gpu());
        // A low-end laptop gains from putting pets on it too.
        let [smart, faces, pets, _] = plans(&pc(4, 7.8, Some(0.1)), &all_on(true));
        assert_eq!([smart, pets], [GPU; 2]);
        assert!(!faces.device.is_gpu());
    }

    #[test]
    fn a_card_that_fails_hands_back_to_the_processor() {
        let hw = pc(16, 32.0, Some(8.0));
        let mut wanted = all_on(true);
        wanted.card_failed[Analysis::Faces.index()] = true;
        let [smart, faces, pets, text] = plans(&hw, &wanted);
        assert_eq!([smart, pets], [GPU; 2]);
        // Faces and text now share the 13 processors.
        assert_eq!(faces, cpu(4, 2));
        assert_eq!(text, cpu(4, 1));
    }

    #[test]
    fn a_single_processor_still_gets_a_thread() {
        let [smart, faces, pets, text] = plans(&pc(1, 2.0, None), &all_on(true));
        assert_eq!([smart, faces, pets, text], [cpu(1, 1); 4]);
    }
}
